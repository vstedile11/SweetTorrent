import { memo } from 'react';
import {
  LayoutGrid,
  Download,
  Upload,
  PauseCircle,
  AlertTriangle,
  Plug,
  Tags,
  Settings,
} from 'lucide-react';
import { useAppStore } from '../store/appStore';
import type { FilterId } from '../lib/types';

/* categoria 2: filtros dos torrents, estilo clássico flat da sidebar */
const filters: { id: FilterId; label: string; icon: typeof LayoutGrid; tone: string }[] = [
  { id: 'all', label: 'Todos os torrents', icon: LayoutGrid, tone: 'text-white icon-glow-white' },
  { id: 'downloading', label: 'Baixando', icon: Download, tone: 'text-accent' },
  { id: 'seeding', label: 'Semeando', icon: Upload, tone: 'text-green' },
  { id: 'paused', label: 'Pausados', icon: PauseCircle, tone: 'text-[#e9b95c] icon-glow-amber' },
  { id: 'error', label: 'Com erro', icon: AlertTriangle, tone: 'text-coral' },
];

export function SidebarComponent({ width, progress }: { width: number; progress: number }) {
  const view = useAppStore((s) => s.view);
  const setView = useAppStore((s) => s.setView);
  const filter = useAppStore((s) => s.filter);
  const setFilter = useAppStore((s) => s.setFilter);
  const torrents = useAppStore((s) => s.torrents);
  const search = useAppStore((s) => s.search);
  const setSearch = useAppStore((s) => s.setSearch);
  const openSettings = useAppStore((s) => s.openSettings);

  const counts: Record<FilterId, number> = {
    all: torrents.length,
    downloading: torrents.filter((t) => t.status === 'downloading' || t.status === 'checking').length,
    seeding: torrents.filter((t) => t.status === 'seeding').length,
    paused: torrents.filter((t) => t.status === 'paused').length,
    error: torrents.filter((t) => t.status === 'error').length,
  };

  const labels = Array.from(
    torrents.reduce((map, t) => {
      for (const tag of t.tags) map.set(tag, (map.get(tag) ?? 0) + 1);
      return map;
    }, new Map<string, number>()).entries(),
  );

  const selectFilter = (id: FilterId) => {
    setView('torrents');
    setFilter(id);
  };

  // morphing contínuo: ao arrastar além do mínimo, conteúdo cheio esvanece e o trilho surge
  const p = progress;
  const expandedOpacity = 1 - p;
  const railOpacity = p;

  return (
    <aside
      className="relative flex shrink-0 flex-col overflow-hidden rounded-2xl border border-white/[0.06] bg-surface/80 shadow-float backdrop-blur-sm"
      style={{ width }}
    >
      {/* camada expandida */}
      <div
        className="flex h-full min-w-0 flex-col"
        style={{
          opacity: expandedOpacity,
          pointerEvents: p < 0.5 ? 'auto' : 'none',
          transform: `translateX(${-p * 10}px)`,
        }}
      >
        {/* 1 · filtros dos torrents */}
        <nav className="flex flex-col gap-0.5 p-2">
          {filters.map((item) => {
            const Icon = item.icon;
            const active = view === 'torrents' && filter === item.id;
            return (
              <button
                key={item.id}
                onClick={() => selectFilter(item.id)}
                className={
                  'flex items-center gap-2.5 overflow-hidden whitespace-nowrap rounded-[10px] px-2.5 py-1.5 text-[12.5px] transition-colors ' +
                  (active
                    ? 'bg-panel-3 text-white'
                    : 'text-[var(--text-muted)] hover:bg-panel-2 hover:text-[#dfe4ea]')
                }
              >
                <Icon size={14} className={active ? item.tone : 'shrink-0 text-[var(--text-faint)]'} />
                <span className="min-w-0 flex-1 truncate text-left">{item.label}</span>
                <span
                  className={
                    'shrink-0 tabular-nums text-[11px] ' +
                    (active ? 'text-[var(--text-muted)]' : 'text-[var(--text-faint)]')
                  }
                >
                  {counts[item.id]}
                </span>
              </button>
            );
          })}
        </nav>

        {/* ── spacer ── */}
        <div className="h-4" />

        {/* 2 · plugins */}
        <div className="px-2">
          <button
            onClick={() => setView('plugins')}
            className={
              'flex w-full items-center gap-2.5 overflow-hidden whitespace-nowrap rounded-[10px] px-2.5 py-1.5 text-[12.5px] transition-colors ' +
              (view === 'plugins'
                ? 'bg-panel-3 text-white'
                : 'text-[var(--text-muted)] hover:bg-panel-2 hover:text-[#dfe4ea]')
            }
          >
            <Plug size={14} className={view === 'plugins' ? 'text-accent' : 'shrink-0 text-[var(--text-faint)]'} />
            <span className="min-w-0 flex-1 truncate text-left">Plugins</span>
          </button>
        </div>

        <div className="mx-3 mt-4 border-t border-line" />

        <div className="px-2 pt-3">
          <div className="mb-1.5 flex items-center gap-1.5 whitespace-nowrap px-2.5 text-[10px] font-semibold uppercase tracking-[0.14em] text-[var(--text-faint)]">
            <Tags size={11} />
            Etiquetas
          </div>
          {labels.length === 0 ? (
            <p className="px-2.5 text-[11px] leading-relaxed text-[var(--text-faint)]">
              Nenhuma etiqueta ainda. Adicione etiquetas nos detalhes de um torrent.
            </p>
          ) : (
            <div className="flex flex-col gap-0.5">
              {labels.map(([tag, count]) => {
                const active = search.trim().toLowerCase() === tag.toLowerCase();
                return (
                  <button
                    key={tag}
                    onClick={() => {
                      setView('torrents');
                      setSearch(active ? '' : tag);
                    }}
                    className={
                      'flex items-center gap-2.5 overflow-hidden whitespace-nowrap rounded-[10px] px-2.5 py-1.5 text-[12.5px] transition-colors ' +
                      (active
                        ? 'bg-panel-3 text-white'
                        : 'text-[var(--text-muted)] hover:bg-panel-2 hover:text-[#dfe4ea]')
                    }
                  >
                    <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-accent" />
                    <span className="min-w-0 flex-1 truncate text-left">{tag}</span>
                    <span className="shrink-0 tabular-nums text-[11px] text-[var(--text-faint)]">{count}</span>
                  </button>
                );
              })}
            </div>
          )}
        </div>

        <div className="flex-1" />

        <div className="border-t border-line p-2">
          <button
            onClick={openSettings}
            className="flex w-full items-center gap-2.5 overflow-hidden whitespace-nowrap rounded-[10px] px-2.5 py-2 text-[12.5px] text-[var(--text-muted)] transition-colors hover:bg-panel-2 hover:text-white"
          >
            <Settings size={14} className="shrink-0 text-[var(--text-faint)]" />
            <span className="font-medium">Configurações</span>
          </button>
        </div>
      </div>

      {/* trilho minimizado — mesmas 3 categorias, mesmas pausas */}
      <div
        className="absolute inset-0 flex flex-col items-center gap-1 p-2"
        style={{
          opacity: railOpacity,
          pointerEvents: p >= 0.5 ? 'auto' : 'none',
          transform: `translateX(${(1 - p) * 8}px)`,
        }}
      >
        {filters.map((item) => {
          const Icon = item.icon;
          const active = view === 'torrents' && filter === item.id;
          return (
            <button
              key={item.id}
              data-tip={item.label + ' · ' + counts[item.id]}
              onClick={() => selectFilter(item.id)}
              className={
                'relative flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] transition-colors ' +
                (active ? 'bg-panel-3' : 'hover:bg-panel-2')
              }
            >
              <Icon size={15} className={active ? item.tone : 'text-[var(--text-faint)]'} />
              {counts[item.id] > 0 && (
                <span className="absolute right-1 top-1 h-1.5 w-1.5 rounded-full bg-accent" />
              )}
            </button>
          );
        })}

        {/* ── spacer ── */}
        <div className="h-3" />

        <button
          data-tip="Plugins"
          onClick={() => setView('plugins')}
          className={
            'flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] transition-colors ' +
            (view === 'plugins' ? 'bg-panel-3' : 'hover:bg-panel-2')
          }
        >
          <Plug size={15} className={view === 'plugins' ? 'text-accent' : 'text-[var(--text-faint)]'} />
        </button>

        <div className="flex-1" />
        <button
          onClick={openSettings}
          data-tip="Configurações"
          className="flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] text-[var(--text-muted)] transition-colors hover:bg-panel-2 hover:text-white"
        >
          <Settings size={15} className="text-[var(--text-faint)]" />
        </button>
      </div>
    </aside>
  );
}

export const Sidebar = memo(SidebarComponent);
