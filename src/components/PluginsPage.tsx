import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, FolderOpen, Loader2, Plug, RefreshCw, Trash2 } from 'lucide-react';
import { engineApi } from '../lib/engine';
import { pluginsApi, type PluginInfo, type StorePlugin } from '../lib/plugins';
import { useAppStore } from '../store/appStore';

/**
 * Página de plugins: um card por plugin, venha ele do disco ou do catálogo
 * (`SweetTorrent-plugins`). O mesmo plugin nunca aparece duas vezes.
 *
 * O botão de estado ao lado do nome é a única ação da loja:
 * Instalado (verde) · Disponível (cinza) · ATUALIZAR (amarelo) ·
 * ATUALIZANDO (amarelo, com spinner). A lixeira vermelha apaga a pasta.
 *
 * memo(): a página só depende de `ui` e do seu próprio estado — sem isso, cada
 * tick de polling do motor (1/s) re-renderizava a árvore inteira à toa.
 */
export const PluginsPage = memo(function PluginsPage() {
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [root, setRoot] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // lista chega por IPC (async): sem essa flag, o estado vazio piscava antes
  // da primeira resposta — só mostramos "nenhum" após carregar
  const [ready, setReady] = useState(false);
  const [store, setStore] = useState<StorePlugin[]>([]);
  const [storeReady, setStoreReady] = useState(false);
  const [storeError, setStoreError] = useState<string | null>(null);
  const [filter, setFilter] = useState<Filter>('all');
  const ui = useAppStore((s) => s.ui);

  const load = useCallback(async () => {
    try {
      setPlugins(await pluginsApi.list());
      setRoot(await pluginsApi.root());
      setError(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setReady(true);
    }
  }, []);

  const loadStore = useCallback(async (force = false) => {
    try {
      setStore(await pluginsApi.store(force));
      setStoreError(null);
    } catch (err) {
      setStoreError(String(err));
    } finally {
      setStoreReady(true);
    }
  }, []);

  useEffect(() => {
    void load();
    void loadStore();
  }, [load, loadStore]);

  const run = useCallback(
    async (id: string, action: () => Promise<unknown>) => {
      setBusy(id);
      try {
        await action();
        await load();
        // o índice fica em cache; cruzar com o disco é feito a cada chamada
        void loadStore();
        window.dispatchEvent(new Event('plugins:changed'));
        setError(null);
      } catch (err) {
        setError(String(err));
      } finally {
        setBusy(null);
      }
    },
    [load, loadStore],
  );

  const install = useCallback(
    async (id: string) => {
      setBusy('install:' + id);
      try {
        await pluginsApi.installFromStore(id);
        await load();
        await loadStore();
        window.dispatchEvent(new Event('plugins:changed'));
        setError(null);
      } catch (err) {
        setError(String(err));
      } finally {
        setBusy(null);
      }
    },
    [load, loadStore],
  );

  const toggle = useCallback(
    (id: string, next: boolean) =>
      void run('enable:' + id, () => pluginsApi.setEnabled(id, next)),
    [run],
  );

  const remove = useCallback(
    async (card: CardModel) => {
      const confirmed = await engineApi
        .ask(`Excluir o plugin "${card.name}"? A pasta dele será apagada.`, 'Excluir plugin')
        .catch(() => false);
      if (!confirmed) return;
      setBusy('remove:' + card.id);
      try {
        await pluginsApi.remove(card.id);
        await load();
        await loadStore();
        window.dispatchEvent(new Event('plugins:changed'));
        setError(null);
      } catch (err) {
        setError(String(err));
      } finally {
        setBusy(null);
      }
    },
    [load, loadStore],
  );

  // um card por id: o instalado manda nos dados locais; o catálogo completa
  // versão publicada e atualização disponível
  const cards = useMemo(() => {
    const byId = new Map<string, CardModel>();
    for (const plugin of plugins) {
      byId.set(plugin.id, {
        id: plugin.id,
        name: plugin.name,
        author: plugin.author,
        description: plugin.description,
        installed: true,
        installedVersion: plugin.version.trim() || null,
        catalogVersion: null,
        updateAvailable: false,
        enabled: plugin.enabled,
        error: plugin.error,
      });
    }
    for (const item of store) {
      const existing = byId.get(item.id);
      if (!existing) {
        byId.set(item.id, {
          id: item.id,
          name: item.name,
          author: item.author,
          description: item.description,
          installed: false,
          installedVersion: null,
          catalogVersion: item.version,
          updateAvailable: false,
          enabled: false,
          error: null,
        });
        continue;
      }
      existing.catalogVersion = item.version;
      existing.updateAvailable = item.updateAvailable;
      // manifesto quebrado: o catálogo é a melhor descrição que temos
      if (existing.error !== null) {
        existing.name = item.name || existing.name;
        existing.description = item.description;
        existing.author = item.author;
      }
    }
    return [...byId.values()].sort(
      (a, b) =>
        a.name.localeCompare(b.name, 'pt-BR', { sensitivity: 'base' }) ||
        a.id.localeCompare(b.id),
    );
  }, [plugins, store]);

  const installedCount = plugins.length;
  const enabled = plugins.filter((plugin) => plugin.enabled && !plugin.error).length;
  const updates = cards.filter((card) => card.updateAvailable).length;
  const visible = filter === 'installed' ? cards.filter((card) => card.installed) : cards;
  const showClouds = ui.clouds && cards.length <= CLOUD_THRESHOLD;
  const loading = !ready || (!storeReady && cards.length === 0 && storeError === null);

  const refreshAll = useCallback(async () => {
    setBusy('reload');
    try {
      await pluginsApi.reload();
      await load();
      await loadStore(true);
      window.dispatchEvent(new Event('plugins:changed'));
      setError(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  }, [load, loadStore]);

  return (
    <div className='panel flex min-h-0 flex-1 flex-col overflow-hidden rounded-field'>
      <div className='flex items-center justify-between gap-4 border-b border-line px-4 py-3'>
        <div className='min-w-0'>
          <div className='flex items-center gap-2'>
            <Plug size={15} className='text-accent' />
            <h2 className='text-[14px] font-semibold tracking-tight text-white'>Plugins</h2>
            <span className='rounded-full bg-panel-2 px-2 py-[1px] text-[10.5px] text-[var(--text-muted)]'>
              {!ready
                ? 'carregando…'
                : installedCount === 0
                  ? 'nenhum instalado'
                  : `${enabled} de ${installedCount} ligado${installedCount === 1 ? '' : 's'}`}
            </span>
          </div>
          <p className='mt-1 text-[11.5px] text-[var(--text-muted)]'>
            Extensões que rodam isoladas do app e só usam o que pedirem no manifesto.
          </p>
        </div>
        <div className='flex shrink-0 items-center gap-0.5 rounded-full border border-line bg-panel-2/60 p-[3px]'>
          <button
            className='flex h-7 w-7 items-center justify-center rounded-full text-[var(--text-muted)] transition-colors hover:bg-panel-3 hover:text-white disabled:opacity-40'
            data-tip='Recarregar plugins e catálogo'
            aria-label='Recarregar plugins e catálogo'
            onClick={() => void refreshAll()}
            disabled={busy !== null}
          >
            <RefreshCw size={13} className={busy === 'reload' ? 'animate-spin' : ''} />
          </button>
          <button
            className='flex h-7 w-7 items-center justify-center rounded-full text-[var(--text-muted)] transition-colors hover:bg-panel-3 hover:text-white'
            data-tip='Abrir pasta de plugins'
            aria-label='Abrir pasta de plugins'
            onClick={() => void pluginsApi.openDir()}
          >
            <FolderOpen size={13} />
          </button>
        </div>
      </div>

      {error ? (
        <div className='flex items-start gap-2 border-b border-coral/20 bg-coral/10 px-4 py-2.5 text-[11.5px] text-coral'>
          <AlertTriangle size={13} className='mt-0.5 shrink-0' />
          <span className='min-w-0 break-words'>{error}</span>
        </div>
      ) : null}

      <div className={'relative min-h-0 flex-1' + (showClouds ? ' plugin-shelf-clouds' : '')}>
        {showClouds && (
          <div
            className='pointer-events-none absolute inset-0 overflow-hidden'
            aria-hidden
            style={{ opacity: ui.cloudOpacity }}
          >
            <img src={CLOUD_URL} className='cloud-img cloud-a' style={{ top: '10%' }} alt='' />
            <img src={CLOUD_URL} className='cloud-img cloud-b' style={{ top: '44%' }} alt='' />
            <img src={CLOUD_URL} className='cloud-img cloud-c' style={{ top: '74%' }} alt='' />
          </div>
        )}
        <div className='absolute inset-0 overflow-y-auto px-4 py-3'>
          {loading ? (
            <div className='flex h-full items-center justify-center'>
              <Loader2 size={16} className='animate-spin text-[var(--text-faint)]' />
            </div>
          ) : (
            <div className='flex flex-col gap-2.5'>
              {/* filtros logo acima do primeiro card */}
              <div className='flex items-center gap-2'>
                <div className='inline-flex items-center gap-0.5 rounded-full border border-line bg-panel-2/60 p-[3px]'>
                  <FilterTab
                    label='Todos'
                    count={cards.length}
                    active={filter === 'all'}
                    onClick={() => setFilter('all')}
                  />
                  <FilterTab
                    label='Instalados'
                    count={installedCount}
                    active={filter === 'installed'}
                    onClick={() => setFilter('installed')}
                  />
                </div>
                {!storeReady ? (
                  <span className='flex items-center gap-1.5 text-[10.5px] text-[var(--text-faint)]'>
                    <Loader2 size={11} className='animate-spin' />
                    carregando catálogo…
                  </span>
                ) : updates > 0 ? (
                  <span className='rounded-full bg-[#f59e0b]/15 px-2 py-[1px] text-[10px] font-semibold text-[#fbbf24] ring-1 ring-[#f59e0b]/30'>
                    {updates} atualizaç{updates === 1 ? 'ão' : 'ões'}
                  </span>
                ) : null}
              </div>

              {storeError ? (
                <div className='flex items-start gap-2 rounded-field border border-coral/20 bg-coral/10 px-3 py-2 text-[11px] text-coral'>
                  <AlertTriangle size={12} className='mt-0.5 shrink-0' />
                  <span className='min-w-0 flex-1 break-words'>{storeError}</span>
                  <button
                    type='button'
                    className='shrink-0 underline'
                    onClick={() => void loadStore(true)}
                  >
                    tentar de novo
                  </button>
                </div>
              ) : null}

              {visible.length === 0 ? (
                <EmptyState filter={filter} root={root} />
              ) : (
                visible.map((card) => (
                  <PluginCard
                    key={card.id}
                    card={card}
                    busy={busy}
                    onToggle={toggle}
                    onInstall={install}
                    onRemove={remove}
                  />
                ))
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
});

// nuvens quando a prateleira está quase vazia (mesma arte da lista)
const CLOUD_URL = '/clouds/cloud.png';
const CLOUD_THRESHOLD = 3;

type Filter = 'all' | 'installed';

/** O que o card precisa, venha do disco ou do catálogo. */
interface CardModel {
  id: string;
  name: string;
  author: string;
  description: string;
  installed: boolean;
  installedVersion: string | null;
  catalogVersion: string | null;
  updateAvailable: boolean;
  enabled: boolean;
  error: string | null;
}

/** Iniciais do avatar: até duas palavras do nome, como "MF"/"MU" da referência. */
function initials(name: string): string {
  const words = name.trim().split(/\s+/).slice(0, 2);
  const text = words.map((w) => w[0] ?? '').join('');
  return (text || '?').toUpperCase();
}

const FilterTab = memo(function FilterTab({
  label,
  count,
  active,
  onClick,
}: {
  label: string;
  count: number;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type='button'
      aria-pressed={active}
      onClick={onClick}
      className={
        'inline-flex h-7 items-center gap-1.5 rounded-full px-3 text-[11.5px] font-medium transition-colors ' +
        (active
          ? 'bg-panel-3 text-white shadow-sm ring-1 ring-line'
          : 'text-[var(--text-muted)] hover:text-white')
      }
    >
      {label}
      <span
        className={
          'text-[10px] tabular-nums text-[var(--text-faint)]' + (active ? '' : ' opacity-70')
        }
      >
        {count}
      </span>
    </button>
  );
});

function EmptyState({ filter, root }: { filter: Filter; root: string }) {
  const installedOnly = filter === 'installed';
  return (
    <div className='flex items-center gap-3 rounded-field border border-dashed border-line bg-panel-2/30 px-4 py-3'>
      <span className='flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-panel-2 ring-1 ring-line'>
        <Plug size={16} className='text-accent' />
      </span>
      <div className='min-w-0 flex-1'>
        <p className='text-[12.5px] font-medium text-white'>
          {installedOnly ? 'Nenhum plugin instalado' : 'Nenhum plugin disponível'}
        </p>
        <p className='mt-0.5 text-[11px] leading-relaxed text-[var(--text-muted)]'>
          {installedOnly ? 'Veja a aba Todos ou coloque a pasta em ' : 'Coloque a pasta em '}
          <code className='break-all rounded bg-panel-3 px-1 py-[1px] text-[10px] text-[#c4b5fd]'>
            {root || '...'}
          </code>
        </p>
      </div>
      <button
        className='btn-primary shrink-0 !px-3 !py-1.5 text-[11.5px]'
        onClick={() => void pluginsApi.openDir()}
      >
        <FolderOpen size={12} />
        <span>Abrir pasta</span>
      </button>
    </div>
  );
}

/** Largura fixa: o texto do estado nunca empurra o nome nem a lixeira. */
const STATE_BASE =
  'inline-flex h-[24px] w-[110px] shrink-0 items-center justify-center gap-1.5 rounded-full text-[9.5px] font-bold uppercase tracking-[0.06em] transition-colors disabled:cursor-default';

const STATE_STYLE: Record<CardState, string> = {
  installed: 'bg-green/15 text-[#7fe0a0] ring-1 ring-green/25',
  available: 'bg-panel-3/70 text-[var(--text-muted)] ring-1 ring-line hover:bg-panel-3 hover:text-white',
  update:
    'bg-[#f59e0b]/15 text-[#fbbf24] ring-1 ring-[#f59e0b]/35 hover:bg-[#f59e0b]/25 hover:text-[#fcd34d]',
  updating: 'bg-[#f59e0b]/15 text-[#fbbf24] ring-1 ring-[#f59e0b]/35 opacity-80',
};

const STATE_LABEL: Record<CardState, string> = {
  installed: 'Instalado',
  available: 'Disponível',
  update: 'Atualizar',
  updating: 'Atualizando',
};

type CardState = 'installed' | 'available' | 'update' | 'updating';

const PluginCard = memo(function PluginCard({
  card,
  busy,
  onToggle,
  onInstall,
  onRemove,
}: {
  card: CardModel;
  busy: string | null;
  onToggle: (id: string, enabled: boolean) => void;
  onInstall: (id: string) => void;
  onRemove: (card: CardModel) => void;
}) {
  const broken = card.error !== null;
  const installing = busy === 'install:' + card.id;
  const removing = busy === 'remove:' + card.id;
  const toggling = busy === 'enable:' + card.id;
  const idle = busy === null;

  const state: CardState = installing
    ? 'updating'
    : !card.installed
      ? 'available'
      : card.updateAvailable
        ? 'update'
        : 'installed';
  const actionable = state === 'available' || state === 'update';

  // luz que segue o ponteiro: retângulo medido uma vez na entrada e escrita
  // coalescida por rAF — sem getBoundingClientRect() síncrono em cada mousemove
  const rectRef = useRef<DOMRect | null>(null);
  const rafRef = useRef(0);
  useEffect(
    () => () => {
      if (rafRef.current) cancelAnimationFrame(rafRef.current);
    },
    [],
  );
  const trackPonteiro = (e: React.MouseEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    if (!rectRef.current) rectRef.current = el.getBoundingClientRect();
    const { clientX, clientY } = e;
    if (rafRef.current) return;
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = 0;
      const r = rectRef.current;
      if (!r) return;
      el.style.setProperty('--mx', clientX - r.left + 'px');
      el.style.setProperty('--my', clientY - r.top + 'px');
    });
  };

  const version = card.installed
    ? `v${card.installedVersion ?? '—'}`
    : card.catalogVersion
      ? `v${card.catalogVersion}`
      : 'v—';
  const newVersion =
    card.installed && card.updateAvailable && card.catalogVersion
      ? ` → v${card.catalogVersion}`
      : '';

  return (
    <div
      className={
        'plugin-card rounded-field border border-line bg-panel-2/40 px-4 pb-3 pt-3.5' +
        (!broken && card.installed && card.enabled ? ' plugin-card-live' : '')
      }
      onMouseEnter={() => {
        rectRef.current = null; // força re-measure (layout pode ter mudado)
      }}
      onMouseMove={trackPonteiro}
    >
      <span className='plugin-spot' />
      {/* cabeçalho: avatar · nome/estado/lixeira · switch */}
      <div className='flex items-start gap-3'>
        <span
          className={
            'flex h-9 w-9 shrink-0 items-center justify-center rounded-xl text-[12px] font-bold ring-1 transition-all duration-300 ' +
            (broken
              ? 'bg-coral/10 text-coral ring-coral/20'
              : card.installed && card.enabled
                ? 'bg-accent/15 text-accent ring-accent/30 shadow-[inset_0_0_10px_rgba(167,139,250,0.35),0_0_14px_rgba(139,92,246,0.28)]'
                : 'bg-panel-3 text-[var(--text-faint)] ring-line')
          }
        >
          {initials(card.name)}
        </span>

        <div className='min-w-0 flex-1'>
          <div className='flex min-w-0 items-center gap-2'>
            <span className='min-w-0 truncate text-[13px] font-semibold text-white'>
              {card.name}
            </span>

            <button
              type='button'
              disabled={!actionable || !idle}
              onClick={() => {
                if (actionable) onInstall(card.id);
              }}
              title={
                state === 'available'
                  ? 'Baixar e instalar'
                  : state === 'update'
                    ? `Atualizar para v${card.catalogVersion ?? '?'}`
                    : state === 'updating'
                      ? 'Instalando…'
                      : 'Já está na versão do catálogo'
              }
              className={
                STATE_BASE +
                ' ' +
                STATE_STYLE[state] +
                (!actionable && state !== 'updating' ? ' cursor-default' : '')
              }
            >
              {state === 'updating' ? <Loader2 size={10} className='animate-spin' /> : null}
              {STATE_LABEL[state]}
            </button>

            <button
              type='button'
              disabled={!card.installed || !idle}
              onClick={() => onRemove(card)}
              title={card.installed ? 'Excluir plugin' : 'Plugin não instalado'}
              aria-label={`Excluir ${card.name}`}
              className={
                'flex h-[24px] w-[24px] shrink-0 items-center justify-center rounded-full transition-colors ' +
                (card.installed
                  ? 'bg-[#ef4444]/10 text-[#f87171] ring-1 ring-[#ef4444]/25 hover:bg-[#ef4444]/20 hover:text-[#fca5a5] disabled:opacity-40'
                  : 'text-[var(--text-faint)] opacity-30 ring-1 ring-line/40')
              }
            >
              {removing ? (
                <Loader2 size={11} className='animate-spin' />
              ) : (
                <Trash2 size={11} />
              )}
            </button>
          </div>

          <p className='mt-0.5 truncate text-[10.5px] tabular-nums text-[var(--text-faint)]'>
            {version}
            {newVersion}
            {card.author ? ` · ${card.author}` : ''}
          </p>
        </div>

        {card.installed ? (
          <button
            type='button'
            role='switch'
            aria-checked={card.enabled}
            aria-label={card.enabled ? 'Desligar plugin' : 'Ligar plugin'}
            disabled={!idle || broken || toggling}
            onClick={() => onToggle(card.id, !card.enabled)}
            className={
              'relative mt-1 inline-flex h-[22px] w-10 shrink-0 items-center rounded-full border transition-colors ' +
              (card.enabled ? 'border-accent/40 bg-accent/35' : 'border-line bg-panel-3') +
              (!idle || broken || toggling ? ' opacity-40' : '')
            }
          >
            <span
              className={
                'inline-block h-3.5 w-3.5 rounded-full bg-white shadow transition-transform ' +
                (card.enabled ? 'translate-x-[19px]' : 'translate-x-[3px]')
              }
            />
          </button>
        ) : null}
      </div>

      {/* descrição e erro */}
      {card.description && !broken ? (
        <p className='mt-2.5 text-[11.5px] leading-relaxed text-[var(--text-muted)]'>
          {card.description}
        </p>
      ) : null}
      {broken ? (
        <p className='mt-2.5 flex items-start gap-1.5 text-[11px] text-coral'>
          <AlertTriangle size={12} className='mt-0.5 shrink-0' />
          <span className='min-w-0 break-words'>{card.error}</span>
        </p>
      ) : null}

      {/* rodapé: selo Official do que veio do catálogo */}
      {!broken && card.catalogVersion ? (
        <div className='mt-3 flex items-center gap-2.5 border-t border-line/60 pt-2.5'>
          <span className='rounded-full bg-[#3b82f6]/15 px-2.5 py-[3px] text-[10.5px] font-semibold text-[#7db4ff] ring-1 ring-[#60a5fa]/25'>
            Official
          </span>
        </div>
      ) : null}
    </div>
  );
});
