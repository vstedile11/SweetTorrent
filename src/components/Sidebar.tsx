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
import { useT } from '../i18n/useT';
import type { FilterId } from '../lib/types';

export function RailButton({
  icon: Icon,
  tip,
  active,
  tone,
  alert,
  focusable,
  onClick,
}: {
  icon: typeof LayoutGrid;
  tip: string;
  active: boolean;
  tone: string;
  alert?: boolean;
  focusable: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      data-tip={tip}
      aria-label={tip}
      aria-pressed={active}
      tabIndex={focusable ? 0 : -1}
      className={
        'group relative flex h-9 w-9 shrink-0 items-center justify-center rounded-lg transition-all duration-150 ' +
        (active
          ? 'bg-hi/[0.06] shadow-[inset_0_1px_0_var(--gloss)]'
          : 'hover:bg-hi/[0.04]')
      }
    >
      {active && (
        <span className="absolute left-0 top-1/2 h-[18px] w-[3px] -translate-y-1/2 rounded-r-full bg-accent" />
      )}
      <Icon
        size={16}
        className={
          'shrink-0 transition-colors duration-150 ' +
          (active ? tone : 'text-[var(--text-faint)] group-hover:text-[var(--text-muted)]')
        }
      />
      {alert && <span className="absolute right-1.5 top-1.5 h-1.5 w-1.5 rounded-full bg-coral" />}
    </button>
  );
}

/** No trilho, etiqueta vira um ponto: o nome e a conta ficam no tooltip. */
function RailDot({
  tip,
  active,
  focusable,
  onClick,
}: {
  tip: string;
  active: boolean;
  focusable: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      data-tip={tip}
      aria-label={tip}
      aria-pressed={active}
      tabIndex={focusable ? 0 : -1}
      className={
        'group flex h-8 w-8 shrink-0 items-center justify-center rounded-[10px] transition-all duration-150 ' +
        (active ? 'bg-accent/10' : 'hover:bg-hi/[0.04]')
      }
    >
      <span
        className={
          'h-2 w-2 rounded-full transition-colors duration-150 ' +
          (active ? 'bg-accent' : 'bg-[var(--text-faint)] group-hover:bg-[var(--text-muted)]')
        }
      />
    </button>
  );
}

export function SidebarComponent({ width, progress }: { width: number; progress: number }) {
  const t = useT();
  const view = useAppStore((s) => s.view);
  const setView = useAppStore((s) => s.setView);
  const active = useAppStore((s) => s.filter);
  const setFilter = useAppStore((s) => s.setFilter);
  const stats = useAppStore((s) => s.stats);
  const torrents = useAppStore((s) => s.torrents);
  const search = useAppStore((s) => s.search);
  const setSearch = useAppStore((s) => s.setSearch);
  const openSettings = useAppStore((s) => s.openSettings);

  /* categoria 2: filtros dos torrents, estilo clássico flat da sidebar */
  const filters: { id: FilterId; label: string; icon: typeof LayoutGrid; tone: string }[] = [
    { id: 'all', label: t.allTorrents, icon: LayoutGrid, tone: 'text-paper' },
    { id: 'downloading', label: t.downloading, icon: Download, tone: 'text-accent' },
    { id: 'seeding', label: t.seeding, icon: Upload, tone: 'text-green' },
    { id: 'paused', label: t.paused, icon: PauseCircle, tone: 'text-amber' },
    { id: 'error', label: t.withError, icon: AlertTriangle, tone: 'text-coral' },
  ];

  // conta por estado para os badges dos filtros
  const counts: Record<FilterId, number> = {
    all: stats.torrents.all,
    downloading: stats.torrents.downloading,
    seeding: stats.torrents.seeding,
    paused: stats.torrents.paused,
    error: stats.torrents.error,
  };

  // etiquetas vêm dos torrents (setTags) — mostra as que existem de verdade
  const tags = Array.from(new Set(torrents.flatMap((t) => t.tags))).sort((a, b) =>
    a.localeCompare(b),
  );
  const tagCount = new Map<string, number>();
  torrents.forEach((torrent) =>
    torrent.tags.forEach((tag) => tagCount.set(tag, (tagCount.get(tag) ?? 0) + 1)),
  );

  // as duas camadas vivem montadas e se cruzam no meio do caminho: o conteúdo
  // faz fade para fora, o trilho faz fade para dentro (nada de "piscar")
  const p = Math.max(0, Math.min(1, progress));
  const faded = p >= 0.5;
  const railOn = p >= 0.5;

  return (
    <aside
      style={{ width }}
      className="relative flex shrink-0 flex-col overflow-hidden whitespace-nowrap pb-1 pt-2"
    >
      <div
        className="flex min-h-0 flex-1 flex-col"
        style={{ opacity: 1 - p, pointerEvents: faded ? 'none' : 'auto' }}
      >
        <div className="min-h-0 flex-1 overflow-y-auto px-1">
          {/* filtros de status — fundo translúcido como a pílula de busca */}
          <nav className="flex flex-col gap-0.5">
            {filters.map((item) => {
              const Icon = item.icon;
              // fica aceso na página de torrents; em Plugins nada aqui acende
              const isActive = view === 'torrents' && active === item.id;
              const count = counts[item.id];
              return (
                <button
                  key={item.id}
                  onClick={() => {
                    if (search) setSearch(''); // limpa a busca ao trocar de filtro
                    setFilter(item.id);
                    setView('torrents');
                  }}
                  className={
                    'group relative flex items-center gap-2.5 overflow-hidden rounded-lg px-2.5 py-2 text-[13px] transition-all duration-150 ' +
                    (isActive
                      ? 'bg-hi/[0.06] text-fg-bright shadow-[inset_0_1px_0_var(--gloss)]'
                      : 'text-[var(--text-muted)] hover:bg-hi/[0.04] hover:text-fg-hi')
                  }
                >
                  {isActive && (
                    <span className="absolute left-0 top-1/2 h-[18px] w-[3px] -translate-y-1/2 rounded-r-full bg-accent" />
                  )}
                  <Icon
                    size={15}
                    className={
                      'shrink-0 transition-colors duration-150 ' +
                      (isActive ? item.tone : 'text-[var(--text-faint)] group-hover:text-[var(--text-muted)]')
                    }
                  />
                  <span className="min-w-0 flex-1 truncate text-left font-medium">{item.label}</span>
                  {count > 0 && (
                    <span
                      className={
                        'min-w-[20px] px-0.5 text-right font-mono text-[10px] tabular-nums ' +
                        (isActive ? 'text-[var(--text-muted)]' : 'text-[var(--text-faint)]')
                      }
                    >
                      {count}
                    </span>
                  )}
                </button>
              );
            })}
          </nav>

          <div className="mx-1 my-4 h-px bg-hi/[0.08]" />

          {/* Plugins — mesmo peso dos filtros, mas item solo */}
          <button
            onClick={() => setView(view === 'plugins' ? 'torrents' : 'plugins')}
            className={
              'group relative flex w-full items-center gap-2.5 overflow-hidden rounded-lg px-2.5 py-2 text-[13px] transition-all duration-150 ' +
              (view === 'plugins'
                ? 'bg-hi/[0.06] text-fg-bright shadow-[inset_0_1px_0_var(--gloss)]'
                : 'text-[var(--text-muted)] hover:bg-hi/[0.04] hover:text-fg-hi')
            }
          >
            {view === 'plugins' && (
              <span className="absolute left-0 top-1/2 h-[18px] w-[3px] -translate-y-1/2 rounded-r-full bg-accent" />
            )}
            <Plug
              size={15}
              className={
                'shrink-0 transition-colors duration-150 ' +
                (view === 'plugins'
                  ? 'text-accent-strong'
                  : 'text-[var(--text-faint)] group-hover:text-[var(--text-muted)]')
              }
            />
            <span className="min-w-0 flex-1 truncate text-left font-medium">{t.plugins}</span>
          </button>

          <div className="mx-1 my-4 h-px bg-hi/[0.08]" />

          {/* categoria 3: etiquetas — tudo em cinza */}
          <div className="px-2.5 pb-2">
            <div className="flex items-center gap-2 text-[10px] font-semibold uppercase tracking-[0.14em] text-[var(--text-faint)]">
              <Tags size={12} className="shrink-0 text-[var(--text-faint)]" />
              <span className="min-w-0 truncate">{t.labels}</span>
            </div>
          </div>
          <div className="flex flex-col gap-0.5">
            {tags.length === 0 ? (
              <p className="px-2.5 py-1.5 text-[11px] leading-relaxed text-[var(--text-faint)]/70">
                {t.noLabelsYet}
              </p>
            ) : (
              tags.map((tag) => {
                const isActive = search.toLowerCase() === tag.toLowerCase();
                return (
                  <button
                    key={tag}
                    onClick={() => {
                      setView('torrents');
                      setSearch(isActive ? '' : tag);
                    }}
                    className={
                      'group flex items-center gap-2.5 overflow-hidden rounded-[10px] px-2.5 py-[7px] text-left text-[12.5px] transition-colors duration-150 ' +
                      (isActive
                        ? 'bg-accent/10 text-paper'
                        : 'text-[var(--text-muted)] hover:bg-row-hover hover:text-fg-hi')
                    }
                  >
                    <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--text-faint)]" />
                    <span className="min-w-0 flex-1 truncate">{tag}</span>
                  </button>
                );
              })
            )}
          </div>
        </div>

        <div className="shrink-0 px-1 pt-2">
          <button
            onClick={openSettings}
            className="group relative flex w-full items-center gap-2.5 overflow-hidden rounded-lg px-2.5 py-2 text-[13px] text-[var(--text-muted)] transition-all duration-150 hover:bg-hi/[0.04] hover:text-fg-hi"
          >
            <Settings
              size={15}
              className="shrink-0 text-[var(--text-faint)] transition-colors duration-150 group-hover:text-[var(--text-muted)]"
            />
            <span className="min-w-0 flex-1 truncate text-left font-medium">{t.settings}</span>
          </button>
        </div>
      </div>

      {/* trilho minimizado: os mesmos destinos por ícone; nome e conta no tooltip */}
      <div
        className="absolute inset-0 flex min-h-0 flex-col items-center px-1 pb-1 pt-2"
        style={{ opacity: p, pointerEvents: railOn ? 'auto' : 'none' }}
      >
        <div className="flex min-h-0 flex-1 flex-col items-center gap-1 overflow-y-auto">
          {filters.map((item) => {
            const isActive = view === 'torrents' && active === item.id;
            const count = counts[item.id];
            return (
              <RailButton
                key={item.id}
                icon={item.icon}
                tip={`${item.label} · ${count}`}
                tone={item.tone}
                active={isActive}
                alert={item.id === 'error' && count > 0}
                focusable={railOn}
                onClick={() => {
                  if (search) setSearch('');
                  setFilter(item.id);
                  setView('torrents');
                }}
              />
            );
          })}

          <span className="my-1.5 h-px w-6 shrink-0 bg-hi/[0.08]" />

          <RailButton
            icon={Plug}
            tip={t.plugins}
            tone="text-accent-strong"
            active={view === 'plugins'}
            focusable={railOn}
            onClick={() => setView(view === 'plugins' ? 'torrents' : 'plugins')}
          />

          {tags.length > 0 && (
            <>
              <span className="my-1.5 h-px w-6 shrink-0 bg-hi/[0.08]" />
              {tags.map((tag) => {
                const isActive = search.toLowerCase() === tag.toLowerCase();
                return (
                  <RailDot
                    key={tag}
                    tip={`${tag} · ${tagCount.get(tag) ?? 0}`}
                    active={isActive}
                    focusable={railOn}
                    onClick={() => {
                      setView('torrents');
                      setSearch(isActive ? '' : tag);
                    }}
                  />
                );
              })}
            </>
          )}
        </div>

        <span className="my-1.5 h-px w-6 shrink-0 bg-hi/[0.08]" />

        <RailButton
          icon={Settings}
          tip={t.settings}
          tone="text-[var(--text-muted)]"
          active={false}
          focusable={railOn}
          onClick={openSettings}
        />
      </div>
    </aside>
  );
}

export const Sidebar = memo(SidebarComponent);
