import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Plus, Link2, FilePlus2, Play, Pause, Trash2, FolderOpen, HardDrive, Loader2, AlertTriangle, Hash,
  ShieldCheck, Download, Upload, Clock, Plug, BookOpen, BarChart3, Globe, Star, Tag, Sparkles,
} from 'lucide-react';
import { useAppStore, getFilteredTorrents } from '../store/appStore';
import { formatBytes, formatSpeed, formatEta, formatPercent, statusTone } from '../lib/format';
import { ContextMenu, type MenuItem } from './ContextMenu';
import type { Torrent } from '../lib/types';
import type { PluginAction, PluginUiContribution } from '../lib/plugins';
import { runPluginAction } from '../lib/pluginBridge';
import { useT, useLocale } from '../i18n/useT';
import type { Messages } from '../i18n';

/* ícones que um plugin pode pedir num botão de interface — nomes curtos, o
   resto cai em Plug. O app não renderiza SVG arbitrário de plugin. */
const UI_ICONS: Record<string, typeof Plug> = {
  book: BookOpen,
  chart: BarChart3,
  clock: Clock,
  globe: Globe,
  shield: ShieldCheck,
  sparkles: Sparkles,
  star: Star,
  tag: Tag,
};

// nuvem servida como arquivo solto em public/clouds/ — troque o PNG na pasta e recarregue
const CLOUD_URL = '/clouds/cloud.png';

// nuvens só aparecem com poucos torrents (espaço vazio abaixo da lista)
const CLOUD_THRESHOLD = 5;

/* ── modelo de colunas ─────────────────────────────────────────────────────
   Cada coluna tem largura em px (exceto "Nome", que é flexível 1fr) e pode
   ser reordenada arrastando o título (como abas de navegador). Ordem e
   larguras ficam em localStorage. */

type ColId =
  | 'name'
  | 'size'
  | 'progress'
  | 'status'
  | 'down'
  | 'up'
  | 'seeds'
  | 'peers'
  | 'remaining';

type ColTitleKey =
  | 'colName'
  | 'colSize'
  | 'colProgress'
  | 'colStatus'
  | 'colDown'
  | 'colUp'
  | 'colSeeds'
  | 'colPeers'
  | 'colRemaining';

interface ColDef {
  titleKey: ColTitleKey;
  align: 'left' | 'right';
  min: number;
  default: number;
  resizable: boolean;
}

const COL_DEFS: Record<ColId, ColDef> = {
  name: { titleKey: 'colName', align: 'left', min: 160, default: 420, resizable: true },
  size: { titleKey: 'colSize', align: 'right', min: 60, default: 90, resizable: true },
  progress: { titleKey: 'colProgress', align: 'left', min: 140, default: 210, resizable: true },
  status: { titleKey: 'colStatus', align: 'left', min: 70, default: 90, resizable: true },
  down: { titleKey: 'colDown', align: 'right', min: 60, default: 90, resizable: true },
  up: { titleKey: 'colUp', align: 'right', min: 60, default: 75, resizable: true },
  seeds: { titleKey: 'colSeeds', align: 'right', min: 56, default: 140, resizable: true },
  peers: { titleKey: 'colPeers', align: 'right', min: 48, default: 85, resizable: true },
  remaining: { titleKey: 'colRemaining', align: 'right', min: 60, default: 90, resizable: true },
};

const DEFAULT_ORDER: ColId[] = ['name', 'progress', 'size', 'status', 'seeds', 'peers', 'down', 'up', 'remaining'];
const ORDER_KEY = 'st.colOrder';
const WIDTHS_KEY = 'st.colWidths';
const QUEUE_KEY = 'st.torrentOrder';

function loadQueue(): string[] {
  try {
    const raw = JSON.parse(localStorage.getItem(QUEUE_KEY) ?? '[]');
    return Array.isArray(raw) ? raw.filter((h): h is string => typeof h === 'string') : [];
  } catch {
    return [];
  }
}

interface Col {
  id: ColId;
  width: number;
}

function loadCols(): Col[] {
  let order = DEFAULT_ORDER;
  let widths: Partial<Record<ColId, number>> = {};
  try {
    const rawOrder = JSON.parse(localStorage.getItem(ORDER_KEY) ?? 'null');
    if (Array.isArray(rawOrder)) {
      const valid = rawOrder.filter((id): id is ColId => id in COL_DEFS);
      const missing = DEFAULT_ORDER.filter((id) => !valid.includes(id));
      order = [...valid, ...missing];
    }
    const rawWidths = JSON.parse(localStorage.getItem(WIDTHS_KEY) ?? 'null');
    if (rawWidths && typeof rawWidths === 'object') widths = rawWidths;
  } catch {
    /* ignore */
  }
  return order.map((id) => {
    const def = COL_DEFS[id];
    const raw = widths[id] ?? def.default;
    const width = Number.isFinite(raw) ? Math.max(def.min, Math.min(1200, Math.round(raw))) : def.default;
    return { id, width };
  });
}

/* ── célula de cada coluna ───────────────────────────────────────────────── */

function statusColor(status: Torrent['status']): string {
  switch (status) {
    case 'downloading':
      return 'text-accent';
    case 'seeding':
      return 'text-green';
    case 'checking':
      return 'text-amber';
    case 'error':
      return 'text-coral';
    default:
      return 'text-[var(--text-muted)]';
  }
}

function Bar({ torrent }: { torrent: Torrent }) {
  // Durante a verificação a barra mostra o andamento do check (é o que está
  // acontecendo agora). O progresso de download de verdade fica no painel de
  // detalhes, que nunca some durante a verificação.
  const checking = torrent.status === 'checking';
  const value = checking ? torrent.checkProgress : torrent.progress;
  const pct = Math.max(0, Math.min(100, value * 100));
  const done = !checking && torrent.progress >= 1;
  const color = done
    ? 'bg-green'
    : torrent.status === 'downloading'
      ? 'bg-accent'
      : torrent.status === 'checking'
        ? 'bg-amber'
        : 'bg-[#3a414c]';
  return (
    <div className="flex items-center gap-2.5">
      <div className="h-[10px] min-w-0 flex-1 overflow-hidden rounded-full bg-[#0b0d12] ring-1 ring-inset ring-white/[0.04]">
        <div
          className={
            'h-full rounded-full ' +
            color +
            ' transition-[width] duration-300' +
            (torrent.status === 'downloading' ? ' bar-shimmer' : '')
          }
          style={{ width: pct + '%' }}
        />
      </div>
      <span className="w-[42px] shrink-0 text-right text-[11px] tabular-nums text-[var(--text-muted)]">
        {pct.toFixed(pct > 0 && pct < 100 ? 1 : 0)}%
      </span>
    </div>
  );
}

function Cell({ id, torrent }: { id: ColId; torrent: Torrent }) {
  const t = useT();
  const locale = useLocale();
  switch (id) {
    case 'name':
      return (
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <p className="truncate font-medium text-[#dfe4ea]">{torrent.name}</p>
            {torrent.tags.map((tag) => (
              <span key={tag} className="chip shrink-0">
                <span className="h-1 w-1 rounded-full bg-accent" />
                {tag}
              </span>
            ))}
          </div>
          {torrent.size === 0 && torrent.status !== 'error' && (
            <p className="mt-0.5 text-[10px] text-[var(--text-faint)]">{t.waitingForMetadata}</p>
          )}
        </div>
      );
    case 'size':
      return <>{torrent.size > 0 ? formatBytes(torrent.size) : '—'}</>;
    case 'progress':
      return <Bar torrent={torrent} />;
    case 'status':
      // "Na fila" é estado real do motor (esperando vaga), não pausa do usuário.
      if (torrent.queued && torrent.status !== 'seeding') {
        return (
          <span className="text-amber" data-tip={t.queuedTip} aria-label={t.queuedTip}>{t.queued}</span>
        );
      }
      return (
        <span className={statusColor(torrent.status)} data-tip={torrent.error ?? undefined}>
          {statusTone(torrent.status, t).label}
          {torrent.userPaused && torrent.status === 'paused' ? t.youSuffix : ''}
        </span>
      );
    case 'down':
      return (
        <>
          {torrent.downloadRate > 0 ? <span className="text-accent">{formatSpeed(torrent.downloadRate)}</span> : '—'}
        </>
      );
    case 'up':
      return (
        <>
          {torrent.uploadRate > 0 ? <span className="text-green">{formatSpeed(torrent.uploadRate)}</span> : '—'}
        </>
      );
    case 'seeds':
      return (
        <>
          <span className={torrent.seeds.connected > 0 ? 'text-green' : ''}>{torrent.seeds.connected}</span>
          {torrent.seeds.total !== null && <span className="text-[var(--text-faint)]">/{torrent.seeds.total}</span>}
        </>
      );
    case 'peers':
      return (
        <>
          <span className={torrent.peers.connected > 0 ? 'text-accent' : ''}>{torrent.peers.connected}</span>
          {torrent.peers.total !== null && <span className="text-[var(--text-faint)]">/{torrent.peers.total}</span>}
        </>
      );
    case 'remaining':
      return <>{torrent.status === 'seeding' ? '—' : formatEta(torrent.etaSeconds, locale)}</>;
  }
}

/* ícone colorido à esquerda da linha: o estado atual do torrent num relance */
function StatusIcon({ torrent }: { torrent: Torrent }) {
  const t = useT();
  if (torrent.status === 'error')
    return <AlertTriangle size={13} className="shrink-0 text-coral" data-tip={t.error} />;
  if (torrent.status === 'checking')
    return <ShieldCheck size={13} className="shrink-0 text-amber" data-tip={t.checkingIntegrity} />;
  if (torrent.queued && torrent.status !== 'seeding')
    return <Clock size={13} className="shrink-0 text-amber" data-tip={t.waitingInQueue} />;
  switch (torrent.status) {
    case 'downloading':
      return <Download size={13} className="shrink-0 text-accent" data-tip={t.statusDownloading} />;
    case 'seeding':
      return <Upload size={13} className="shrink-0 text-green" data-tip={t.statusSeeding} />;
    case 'paused':
      return <Pause size={13} className="shrink-0 text-[#5b6472]" data-tip={t.statusPaused} />;
    default:
      return <Play size={13} className="shrink-0 text-[#5b6472]" data-tip={t.waiting} />;
  }
}

function Row({
  torrent,
  index,
  selected,
  zebra,
  dragging,
  cols,
  template,
  onSelect,
  onContextMenu,
  onPointerDown,
  innerRef,
}: {
  torrent: Torrent;
  index: number;
  selected: boolean;
  zebra: boolean;
  dragging: boolean;
  cols: Col[];
  template: string;
  onSelect: () => void;
  onContextMenu: (e: React.MouseEvent) => void;
  onPointerDown: (e: React.PointerEvent) => void;
  innerRef: (el: HTMLDivElement | null) => void;
}) {
  return (
    <div
      ref={innerRef}
      onPointerDown={onPointerDown}
      onClick={onSelect}
      onContextMenu={onContextMenu}
      className={
        'group grid cursor-grab items-center gap-x-4 border-l-2 py-2 text-[12px] tabular-nums transition-colors ' +
        (dragging
          ? 'border-accent/60 bg-accent/10'
          : selected
            ? 'border-accent bg-panel-3'
            : 'border-transparent hover:bg-panel-2' + (zebra && index % 2 === 1 ? ' bg-panel-2/40' : ''))
      }
      style={{ gridTemplateColumns: template, paddingLeft: 12, paddingRight: 24 }}
    >
      <span className="flex items-center gap-3 pl-1 text-[11px] text-[var(--text-faint)]">
        <StatusIcon torrent={torrent} />
        {index + 1}
      </span>
      {cols.map((c) => {
        const def = COL_DEFS[c.id];
        return (
          <div
            key={c.id}
            className={
              'min-w-0 ' +
              (def.align === 'right' ? 'text-right' : 'text-left') +
              (c.id === 'name' || c.id === 'progress' ? '' : ' text-[var(--text-muted)]')
            }
          >
            <Cell id={c.id} torrent={torrent} />
          </div>
        );
      })}
      <div />
    </div>
  );
}

function TorrentListComponent({
  pluginActions = [],
  uiActions = [],
  onPluginUi,
}: {
  pluginActions?: PluginAction[];
  uiActions?: PluginUiContribution[];
  onPluginUi?: (contrib: PluginUiContribution, rect: DOMRect) => void;
}) {
  const t = useT();
  const locale = useLocale();
  const [menu, setMenu] = useState<{ x: number; y: number; hash: string } | null>(null);
  const torrents = useAppStore((s) => s.torrents);
  const filter = useAppStore((s) => s.filter);
  const search = useAppStore((s) => s.search);
  const selectedId = useAppStore((s) => s.selectedId);
  const engine = useAppStore((s) => s.engine);
  const zebra = useAppStore((s) => s.ui.zebraRows);
  const clouds = useAppStore((s) => s.ui.clouds);
  const cloudOpacity = useAppStore((s) => s.ui.cloudOpacity);
  const selectTorrent = useAppStore((s) => s.selectTorrent);
  const openAddModal = useAppStore((s) => s.openAddModal);
  const pickTorrentFile = useAppStore((s) => s.pickTorrentFile);
  const pauseTorrent = useAppStore((s) => s.pauseTorrent);
  const resumeTorrent = useAppStore((s) => s.resumeTorrent);
  const recheckTorrent = useAppStore((s) => s.recheckTorrent);
  const confirmRemoveTorrent = useAppStore((s) => s.confirmRemoveTorrent);
  const revealTorrent = useAppStore((s) => s.revealTorrent);

  const [cols, setCols] = useState<Col[]>(loadCols);
  const [dragCol, setDragCol] = useState<ColId | null>(null);
  const [queue, setQueue] = useState<string[]>(loadQueue);
  const [dragHash, setDragHash] = useState<string | null>(null);
  const rowRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const dragState = useRef<{ hash: string; startY: number; moved: boolean } | null>(null);
  const suppressClick = useRef(false);
  const queueRef = useRef(queue);
  queueRef.current = queue;
  const colsRef = useRef(cols);
  colsRef.current = cols;
  const headerRefs = useRef<Partial<Record<ColId, HTMLDivElement | null>>>({});

  // persistência com debounce
  useEffect(() => {
    const id = setTimeout(() => {
      localStorage.setItem(ORDER_KEY, JSON.stringify(cols.map((c) => c.id)));
      const widths: Partial<Record<ColId, number>> = {};
      for (const c of cols) if (COL_DEFS[c.id].resizable) widths[c.id] = c.width;
      localStorage.setItem(WIDTHS_KEY, JSON.stringify(widths));
    }, 250);
    return () => clearTimeout(id);
  }, [cols]);

  const setWidth = useCallback((id: ColId, width: number) => {
    setCols((prev) => prev.map((c) => (c.id === id ? { ...c, width } : c)));
  }, []);

  const moveCol = useCallback((id: ColId, beforeId: ColId) => {
    setCols((prev) => {
      const from = prev.findIndex((c) => c.id === id);
      const to = prev.findIndex((c) => c.id === beforeId);
      if (from < 0 || to < 0 || from === to) return prev;
      const next = [...prev];
      const [moved] = next.splice(from, 1);
      next.splice(to, 0, moved);
      return next;
    });
  }, []);

  // redimensionar: agarra a borda direita do cabeçalho
  const startResize = useCallback(
    (id: ColId, e: React.PointerEvent) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      const startX = e.clientX;
      const startW = colsRef.current.find((c) => c.id === id)?.width ?? COL_DEFS[id].default;
      const min = COL_DEFS[id].min;
      const max = Math.round(window.innerWidth * 0.7);
      document.body.style.userSelect = 'none';
      document.body.style.cursor = 'col-resize';
      const onMove = (ev: PointerEvent) => {
        const w = Math.max(min, Math.min(max, startW + (ev.clientX - startX)));
        setWidth(id, Math.round(w));
      };
      const onUp = () => {
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', onUp);
        document.body.style.userSelect = '';
        document.body.style.cursor = '';
      };
      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
    },
    [setWidth],
  );

  // reordenar: arrasta o título; troca de posição ao vivo ao passar pelo centro da vizinha
  const startReorder = useCallback(
    (id: ColId, e: React.PointerEvent) => {
      if (e.button !== 0) return;
      e.preventDefault();
      setDragCol(id);
      document.body.style.userSelect = 'none';
      document.body.style.cursor = 'grabbing';
      const findUnder = (x: number): ColId | null => {
        for (const c of colsRef.current) {
          const el = headerRefs.current[c.id];
          if (!el) continue;
          const r = el.getBoundingClientRect();
          if (x >= r.left && x <= r.right) return c.id;
        }
        return null;
      };
      const onMove = (ev: PointerEvent) => {
        const target = findUnder(ev.clientX);
        if (target && target !== id) moveCol(id, target);
      };
      const onUp = () => {
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', onUp);
        document.body.style.userSelect = '';
        document.body.style.cursor = '';
        setDragCol(null);
      };
      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
    },
    [moveCol],
  );

  // fila manual: novos torrents entram no topo da ordem salva; hashes removidos são descartados
  useEffect(() => {
    setQueue((prev) => {
      const alive = torrents.map((t) => t.infoHash);
      const aliveSet = new Set(alive);
      const kept = prev.filter((h) => aliveSet.has(h));
      const added = alive.filter((h) => !kept.includes(h));
      const next = [...added, ...kept];
      if (next.length === prev.length && next.every((h, i) => h === prev[i])) return prev;
      return next;
    });
  }, [torrents]);

  useEffect(() => {
    const id = setTimeout(() => localStorage.setItem(QUEUE_KEY, JSON.stringify(queue)), 250);
    return () => clearTimeout(id);
  }, [queue]);

  const moveQueue = useCallback((hash: string, targetHash: string) => {
    if (hash === targetHash) return;
    setQueue((prev) => {
      const from = prev.indexOf(hash);
      const to = prev.indexOf(targetHash);
      if (from < 0 || to < 0) return prev;
      const next = [...prev];
      next.splice(from, 1);
      next.splice(to, 0, hash);
      return next;
    });
  }, []);

  // arrastar linha: ao vivo, como nas colunas; clique subsequente é suprimido
  const startRowDrag = useCallback(
    (hash: string, e: React.PointerEvent) => {
      suppressClick.current = false;
      if (e.button !== 0) return;
      dragState.current = { hash, startY: e.clientY, moved: false };
      const onMove = (ev: PointerEvent) => {
        const st = dragState.current;
        if (!st) return;
        if (!st.moved) {
          if (Math.abs(ev.clientY - st.startY) < 5) return;
          st.moved = true;
          setDragHash(st.hash);
          document.body.style.userSelect = 'none';
          document.body.style.cursor = 'grabbing';
        }
        let target: string | null = null;
        for (const [h, el] of Object.entries(rowRefs.current)) {
          if (!el) continue;
          const r = el.getBoundingClientRect();
          if (ev.clientY >= r.top && ev.clientY <= r.bottom) {
            target = h;
            break;
          }
        }
        if (target && target !== st.hash) moveQueue(st.hash, target);
      };
      const onUp = () => {
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', onUp);
        if (dragState.current?.moved) suppressClick.current = true;
        dragState.current = null;
        setDragHash(null);
        document.body.style.userSelect = '';
        document.body.style.cursor = '';
      };
      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
    },
    [moveQueue],
  );

  const template = useMemo(
    () => '52px ' + cols.map((c) => `${c.width}px`).join(' ') + ' minmax(0,1fr)',
    [cols],
  );
  const minWidth = useMemo(
    () => 52 + cols.reduce((sum, c) => sum + c.width, 0) + 16 * (cols.length + 1) + 36,
    [cols],
  );

  const filtered = useMemo(() => {
    const list = getFilteredTorrents(torrents, filter, search);
    if (queue.length === 0) return list;
    const idx = new Map(queue.map((h, i) => [h, i]));
    return [...list].sort((a, b) => (idx.get(a.infoHash) ?? -1) - (idx.get(b.infoHash) ?? -1));
  }, [torrents, filter, search, queue]);
  const selected = torrents.find((t) => t.infoHash === selectedId);
  const menuTorrent = menu ? torrents.find((t) => t.infoHash === menu.hash) : undefined;

  const menuItems: MenuItem[] = menuTorrent
    ? [
        menuTorrent.status === 'paused'
          ? { label: t.resume, icon: <Play size={13} />, onClick: () => void resumeTorrent(menuTorrent.infoHash) }
          : {
              label: t.pause,
              icon: <Pause size={13} />,
              disabled: menuTorrent.status === 'error',
              onClick: () => void pauseTorrent(menuTorrent.infoHash),
            },
        {
          label: t.verifyIntegrity,
          icon: <ShieldCheck size={13} />,
          disabled: menuTorrent.status === 'checking',
          onClick: () => void recheckTorrent(menuTorrent.infoHash),
        },
        {
          label: t.openDestinationFolder,
          icon: <FolderOpen size={13} />,
          disabled: !menuTorrent.savePath,
          onClick: () => void revealTorrent(menuTorrent.infoHash),
        },
        {
          label: t.copyMagnetLink,
          icon: <Link2 size={13} />,
          onClick: () => void navigator.clipboard?.writeText(menuTorrent.magnet),
        },
        {
          label: t.copyInfoHash,
          icon: <Hash size={13} />,
          onClick: () => void navigator.clipboard?.writeText(menuTorrent.infoHash),
        },
        {
          label: t.remove,
          icon: <Trash2 size={13} />,
          danger: true,
          onClick: () => void confirmRemoveTorrent(menuTorrent.infoHash),
        },
        // itens dos plugins vêm por último, separados e com o nome do plugin à direita
        ...pluginActions.map((action, index) => ({
          label: action.label,
          icon: <Plug size={13} />,
          shortcut: action.pluginName,
          dividerBefore: index === 0,
          onClick: () => runPluginAction(action, menuTorrent),
        })),
      ]
    : [];
  const canPause =
    selected !== undefined &&
    (selected.status === 'downloading' || selected.status === 'seeding' || selected.status === 'checking');
  const canResume = selected?.status === 'paused';
  const engineReady = engine.state === 'ready';

  return (
    <div className="panel flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Toolbar */}
      <div className="flex items-center gap-1 border-b border-line px-3 py-2">
        <button className="btn-primary !px-3 !py-1.5" onClick={() => openAddModal()}>
          <Plus size={14} />
          <span>{t.addTorrent}</span>
        </button>
        <div className="mx-1.5 h-5 w-px bg-line" />
        <button className="btn-icon" data-tip={t.addMagnetTip} aria-label={t.addMagnetTip} onClick={() => openAddModal()}>
          <Link2 size={15} />
        </button>
        <button className="btn-icon" data-tip={t.openTorrentFileTip} aria-label={t.openTorrentFileTip} onClick={() => void pickTorrentFile()}>
          <FilePlus2 size={15} />
        </button>
        <div className="mx-1.5 h-5 w-px bg-line" />
        <button
          className="btn-icon"
          data-tip={t.resumeSelected} aria-label={t.resumeSelected}
          disabled={!canResume}
          onClick={() => selected && void resumeTorrent(selected.infoHash)}
        >
          <Play size={15} />
        </button>
        <button
          className="btn-icon"
          data-tip={t.pauseSelected} aria-label={t.pauseSelected}
          disabled={!canPause}
          onClick={() => selected && void pauseTorrent(selected.infoHash)}
        >
          <Pause size={15} />
        </button>
        <button
          className="btn-icon"
          data-tip="Verificar integridade" aria-label="Verificar integridade"
          disabled={!selected || selected.status === 'checking'}
          onClick={() => selected && void recheckTorrent(selected.infoHash)}
        >
          <ShieldCheck size={15} />
        </button>
        <button
          className="btn-icon"
          data-tip={t.removeTip} aria-label={t.removeTip}
          disabled={!selected}
          onClick={() => selected && void confirmRemoveTorrent(selected.infoHash)}
        >
          <Trash2 size={15} />
        </button>
        <button
          className="btn-icon"
          data-tip={t.openDestination} aria-label={t.openDestination}
          disabled={!selected || !selected.savePath}
          onClick={() => selected && void revealTorrent(selected.infoHash)}
        >
          <FolderOpen size={15} />
        </button>

        <div className="flex-1" />
        {uiActions.map((contrib) => {
          const Icon = UI_ICONS[contrib.icon] ?? Plug;
          return (
            <button
              key={contrib.pluginId + ':' + contrib.id}
              className="btn-icon"
              data-plugin-ui={contrib.id}
              data-tip={contrib.label}
              aria-label={contrib.label}
              onClick={(event) => onPluginUi?.(contrib, event.currentTarget.getBoundingClientRect())}
            >
              <Icon size={15} />
            </button>
          );
        })}
        <span className="text-[11px] tabular-nums text-[var(--text-faint)]">
          {t.torrentCount(filtered.length)}
        </span>
      </div>

      {/* Header + rows compartilham o mesmo scroll, então as colunas nunca desalinham */}
      <div className="min-h-0 flex-1 overflow-auto">
        <div className="flex min-h-full flex-col" style={{ minWidth: minWidth }}>
          <div
            className={'sticky top-0 z-10 grid gap-x-4 border-b border-line bg-panel-2 py-1.5'}
            style={{ gridTemplateColumns: template, paddingLeft: 12, paddingRight: 24 }}
          >
            <span />
            {cols.map((c) => {
              const def = COL_DEFS[c.id];
              const dragging = dragCol === c.id;
              return (
                <div
                  key={c.id}
                  ref={(el) => {
                    headerRefs.current[c.id] = el;
                  }}
                  className={
                    'group/th relative flex items-center ' +
                    (def.align === 'right' ? 'justify-end' : 'justify-start') +
                    (dragging ? ' rounded bg-accent/15' : '')
                  }
                >
                  <span
                    onPointerDown={(e) => startReorder(c.id, e)}
                    data-tip={t.reorderColumn} aria-label={t.reorderColumn}
                    className={
                      'th cursor-grab min-w-0 truncate rounded px-1 py-0.5 transition-colors hover:text-[var(--text-muted)] active:cursor-grabbing ' +
                      (dragging ? '!text-white' : '')
                    }
                  >
                    {t[def.titleKey]}
                  </span>
                  <span
                    onPointerDown={(e) => startResize(c.id, e)}
                    data-tip={t.resizeColumn} aria-label={t.resizeColumn}
                    className="absolute -right-[7px] -top-1.5 -bottom-1.5 z-20 w-3.5 cursor-col-resize"
                  >
                    <span className="absolute left-1/2 top-0 h-full w-px -translate-x-1/2 bg-line transition-colors duration-150 group-hover/th:bg-accent" />
                  </span>
                </div>
              );
            })}
            <div />
          </div>

          {filtered.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 px-8 py-10 text-center">
              <div className="flex h-12 w-12 items-center justify-center rounded-xl bg-panel-2 ring-1 ring-line">
                {engine.state === 'starting' ? (
                  <Loader2 size={20} className="animate-spin text-[var(--text-faint)]" />
                ) : engine.state === 'error' || engine.state === 'unavailable' ? (
                  <AlertTriangle size={20} className="text-coral" />
                ) : (
                  <HardDrive size={20} className="text-[var(--text-faint)]" />
                )}
              </div>
              <div>
                <p className="text-[13px] font-medium text-[#dfe4ea]">
                  {engine.state === 'starting'
                    ? t.engineStarting
                    : engine.state === 'error' || engine.state === 'unavailable'
                      ? t.engineUnavailable
                      : search
                        ? t.noResultsFor(search)
                        : torrents.length > 0
                          ? t.noTorrentsInFilter
                          : t.noTorrentsYet}
                </p>
                <p className="mt-1 max-w-sm text-[11.5px] leading-relaxed text-[var(--text-faint)]">
                  {engine.state === 'starting'
                    ? t.engineStartingHint
                    : engine.state === 'error' || engine.state === 'unavailable'
                      ? (engine.message ?? 'Não foi possível iniciar o motor. Veja os detalhes no rodapé.')
                      : search
                        ? t.noResultsHint
                        : torrents.length > 0
                          ? t.noTorrentsInFilterHint
                          : engineReady
                            ? t.addFirstTorrentHint
                            : t.waitForEngineHint}
                </p>
              </div>
            </div>
          ) : (
            <div className="divide-y divide-[#1c2026]">
              {filtered.map((torrent, index) => (
                <Row
                  key={torrent.infoHash}
                  torrent={torrent}
                  index={index}
                  selected={torrent.infoHash === selectedId}
                  zebra={zebra}
                  dragging={dragHash === torrent.infoHash}
                  cols={cols}
                  template={template}
                  innerRef={(el) => {
                    rowRefs.current[torrent.infoHash] = el;
                  }}
                  onPointerDown={(e) => startRowDrag(torrent.infoHash, e)}
                  onSelect={() => {
                    if (suppressClick.current) {
                      suppressClick.current = false;
                      return;
                    }
                    selectTorrent(torrent.infoHash);
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    selectTorrent(torrent.infoHash);
                    setMenu({ x: e.clientX, y: e.clientY, hash: torrent.infoHash });
                  }}
                />
              ))}
            </div>
          )}

          {clouds && filtered.length <= CLOUD_THRESHOLD && (
            <div className="clouds-band" aria-hidden style={{ opacity: cloudOpacity }}>
              <img src={CLOUD_URL} className="cloud-img cloud-a" alt="" />
              <img src={CLOUD_URL} className="cloud-img cloud-b" alt="" />
              <img src={CLOUD_URL} className="cloud-img cloud-c" alt="" />
            </div>
          )}
        </div>
      </div>

      {menu && menuTorrent && (
        <ContextMenu x={menu.x} y={menu.y} items={menuItems} onClose={() => setMenu(null)} />
      )}
    </div>
  );
}

export const TorrentList = memo(TorrentListComponent);
