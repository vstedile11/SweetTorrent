import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type AnimationEvent as ReactAnimationEvent } from 'react';
import { AlertTriangle, X } from 'lucide-react';
import { Sidebar } from './components/Sidebar';
import { TopBar } from './components/TopBar';
import { TorrentList } from './components/TorrentList';
import { DetailsPanel } from './components/DetailsPanel';
import { AddTorrentModal } from './components/AddTorrentModal';
import { RemoveTorrentModal } from './components/RemoveTorrentModal';
import { SettingsModal } from './components/SettingsModal';
import { DropOverlay } from './components/DropOverlay';
import { PluginsPage } from './components/PluginsPage';
import { PluginHost, type PluginAction, type PluginPanel } from './components/PluginHost';
import type { PluginUiContribution } from './lib/plugins';
import { GlobalTooltip } from './components/GlobalTooltip';
import { useAppStore, type ViewId } from './store/appStore';
import { engineApi, isDesktop, type AppUpdateInfo } from './lib/engine';
import { useT } from './i18n/useT';
import { applyTheme, watchSystemTheme } from './lib/theme';

const SIDEBAR_KEY = 'st.sidebarWidth';
const DETAILS_KEY = 'st.detailsHeight';
const SIDEBAR_DEFAULT = 228;
const DETAILS_DEFAULT = 290;

// faixa de colapso: arrastar além do mínimo interpola tamanho + conteúdo até a versão minimizada
const SIDEBAR_MIN = 150; // abaixo disto começa a virar trilho
const SIDEBAR_STRIP = 56; // totalmente minimizada
const SIDEBAR_MAX = 420;
const DETAILS_MIN = 150;
const DETAILS_STRIP = 38;
const DETAILS_MAX = 640;

const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(max, v));
// progresso 0 (cheio) → 1 (minimizado), linear ao tamanho
const progress = (size: number, min: number, strip: number) => clamp((min - size) / (min - strip), 0, 1);

function stored(key: string, fallback: number) {
  const v = Number(localStorage.getItem(key));
  return Number.isFinite(v) && v >= 30 ? v : fallback;
}

// easeInOutSine: linear no meio, macio nas pontas — "suave como manteiga"
const ease = (t: number) => -(Math.cos(Math.PI * t) - 1) / 2;

/** Divisória: deltas coalescidos em rAF (≤1 update/frame). Clique (sem arrastar) alterna. */
function Splitter({
  vertical,
  onDelta,
  onReset,
  onToggle,
  onDragStart,
  onDragEnd,
}: {
  vertical: boolean;
  onDelta: (dx: number, dy: number) => void;
  onReset: () => void;
  onToggle: () => void;
  onDragStart?: () => void;
  onDragEnd?: () => void;
}) {
  const t = useT();
  const origin = useRef<{ x: number; y: number } | null>(null);
  const moved = useRef(0);
  const acc = useRef({ dx: 0, dy: 0 });
  const raf = useRef(0);
  const elRef = useRef<HTMLDivElement>(null);
  const pointerId = useRef<number | null>(null);
  const deltaRef = useRef(onDelta);
  deltaRef.current = onDelta;
  const toggleRef = useRef(onToggle);
  toggleRef.current = onToggle;
  const dragEndRef = useRef(onDragEnd);
  dragEndRef.current = onDragEnd;

  useEffect(() => () => cancelAnimationFrame(raf.current), []);

  // encerra o gesto: flusha o delta acumulado, solta capture/cursor e decide
  // entre toggle (clique) ou settle (arrasto). click=false também serve para
  // abortar quando a janela perde o foco no meio do arrasto.
  const endDrag = useCallback((click: boolean) => {
    if (!origin.current) return;
    origin.current = null;
    if (raf.current) {
      cancelAnimationFrame(raf.current);
      raf.current = 0;
    }
    const { dx, dy } = acc.current;
    acc.current = { dx: 0, dy: 0 };
    if (dx !== 0 || dy !== 0) deltaRef.current(dx, dy);
    const el = elRef.current;
    const pid = pointerId.current;
    if (el && pid !== null && el.hasPointerCapture(pid)) {
      try {
        el.releasePointerCapture(pid);
      } catch {
        /* já solto pelo sistema */
      }
    }
    pointerId.current = null;
    document.body.style.userSelect = '';
    document.body.style.cursor = '';
    if (click) toggleRef.current();
    else dragEndRef.current?.();
  }, []);

  // janela minimizada/oculta no meio do arrasto → solta imediatamente
  useEffect(() => {
    const abort = () => endDrag(false);
    const onVis = () => {
      if (document.hidden) abort();
    };
    window.addEventListener('blur', abort);
    document.addEventListener('visibilitychange', onVis);
    return () => {
      window.removeEventListener('blur', abort);
      document.removeEventListener('visibilitychange', onVis);
    };
  }, [endDrag]);

  const schedule = useCallback(() => {
    if (raf.current) return;
    raf.current = requestAnimationFrame(() => {
      raf.current = 0;
      const { dx, dy } = acc.current;
      if (dx === 0 && dy === 0) return;
      acc.current = { dx: 0, dy: 0 };
      deltaRef.current(dx, dy);
    });
  }, []);

  return (
    <div
      ref={elRef}
      role="separator"
      aria-orientation={vertical ? 'vertical' : 'horizontal'}
      data-tip={t.dragToReorder}
      data-tip-follow={vertical ? 'side' : 'above'}
      className={
        'group relative z-10 flex shrink-0 items-center justify-center ' +
        (vertical ? 'w-3 cursor-col-resize' : 'h-3 w-full cursor-row-resize')
      }
      onPointerDown={(e) => {
        e.preventDefault();
        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        pointerId.current = e.pointerId;
        origin.current = { x: e.clientX, y: e.clientY };
        moved.current = 0;
        acc.current = { dx: 0, dy: 0 };
        document.body.style.userSelect = 'none';
        document.body.style.cursor = vertical ? 'col-resize' : 'row-resize';
        onDragStart?.();
      }}
      onPointerMove={(e) => {
        if (!origin.current) return;
        const dx = e.clientX - origin.current.x;
        const dy = e.clientY - origin.current.y;
        if (dx === 0 && dy === 0) return;
        origin.current = { x: e.clientX, y: e.clientY };
        moved.current += Math.abs(dx) + Math.abs(dy);
        acc.current.dx += dx;
        acc.current.dy += dy;
        schedule();
      }}
      onPointerUp={() => endDrag(moved.current < 4)}
      onPointerCancel={() => endDrag(false)}
      onDoubleClick={onReset}
    >
      <span
        className={
          'rounded-full bg-hi/[0.08] transition-colors duration-150 group-hover:bg-accent/60 ' +
          (vertical ? 'h-10 w-[2.5px]' : 'h-[2.5px] w-10')
        }
      />
    </div>
  );
}

export default function App() {
  const t = useT();
  const error = useAppStore((s) => s.error);
  const dismissError = useAppStore((s) => s.dismissError);
  const setError = useAppStore((s) => s.setError);
  const view = useAppStore((s) => s.view);
  /* Crossfade com slots estáveis: duas camadas permanentes no DOM e cada página
     vive na sua — quando a antiga vira "leaving" ela só troca de classe, sem
     desmontar/remontar (a remontagem no frame 0 era o travão do fade). As duas
     animam opacity juntas: linear, 80ms. O estado deriva do render, nunca de
     useEffect — senão a animação recomeça um frame depois (o "pulo"). */
  const [xfade, setXfade] = useState<{
    slots: [ViewId | null, ViewId | null];
    active: 0 | 1;
  }>({ slots: [view, null], active: 0 });
  if (xfade.slots[xfade.active] !== view) {
    const target = (1 - xfade.active) as 0 | 1;
    const slots: [ViewId | null, ViewId | null] = [xfade.slots[0], xfade.slots[1]];
    slots[target] = view;
    setXfade({ slots, active: target });
  }
  const fading = xfade.slots[1 - xfade.active] !== null;
  const onEnterEnd = (e: ReactAnimationEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    setXfade((x) => {
      const other = (1 - x.active) as 0 | 1;
      if (x.slots[other] === null) return x;
      const slots: [ViewId | null, ViewId | null] =
        x.active === 0 ? [x.slots[0], null] : [null, x.slots[1]];
      return { slots, active: x.active };
    });
  };

  // painel de plugin aberto e itens de menu que os plugins registraram
  const [pluginPanel, setPluginPanel] = useState<PluginPanel | null>(null);
  const [pluginMenu, setPluginMenu] = useState<PluginAction[]>([]);
  const [pluginUi, setPluginUi] = useState<PluginUiContribution[]>([]);
  // array estável para o TorrentList memoizado
  const listToolbarUi = useMemo(() => pluginUi.filter((c) => c.slot === 'list-toolbar'), [pluginUi]);
  const searchToolbarUi = useMemo(() => pluginUi.filter((c) => c.slot === 'search-toolbar'), [pluginUi]);
  // botão de plugin na barra da lista: clique abre o popover logo abaixo; clicar
  // de novo no mesmo botão fecha (toggle pela chave do botão).
  const onPluginUi = useCallback((contrib: PluginUiContribution, rect: DOMRect) => {
    // geometria pedida pelo plugin (clampada pelo host) decide tamanho e
    // alinhamento do popover: 'start' = borda esquerda no botão, 'end' =
    // borda direita no botão (deixa o X logo abaixo dele), padrão = centro
    const geo = contrib.panel;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const width = Math.min(geo?.w || 440, vw * 0.92);
    const top = rect.bottom + 8;
    const align = geo?.align || '';
    const rawLeft =
      align === 'start' ? rect.left : align === 'end' ? rect.right - width : rect.left + rect.width / 2 - width / 2;
    const left = Math.min(Math.max(8, rawLeft), Math.max(8, vw - width - 8));
    const height = Math.min(geo?.h || 640, vh - top - 8);
    setPluginPanel((current) => {
      const key = contrib.pluginId + ':' + contrib.id;
      if (current?.anchorKey === key) return null;
      return {
        pluginId: contrib.pluginId,
        title: contrib.label,
        anchorKey: key,
        anchor: { top, left, width, height },
      };
    });
  }, []);
  // trocar de página fecha qualquer popover ancorado (a âncora saiu de cena)
  useEffect(() => {
    setPluginPanel((p) => (p?.anchor ? null : p));
  }, [view]);

  const [appUpdate, setAppUpdate] = useState<AppUpdateInfo | null>(null);
  const checkUpdate = useCallback(async () => {
    if (!isDesktop()) return;
    try {
      // sem atualização o retorno é null: a pílula de versão já mostra
      // "na versão mais recente" — nada de erro vermelho para um sucesso
      setAppUpdate(await engineApi.checkAppUpdate());
    } catch (err) {
      console.warn('Failed to check app update:', err);
      setError(`${t.updateCheckFailed} ${String(err)}`);
    }
  }, [setError, t]);
  useEffect(() => {
    void checkUpdate();
  }, [checkUpdate]);

  // Bandeja e notificações nativas são desenhadas fora do React: recebem o
  // idioma atual ao abrir e a cada troca.
  const language = useAppStore((state) => state.ui.language);
  useEffect(() => {
    if (isDesktop()) void engineApi.setLanguage(language);
  }, [language]);

  // O tema também tem vida fora do React: a cor de fundo da janela (o WebView2
  // pinta antes do primeiro frame) e o preferes-color-scheme dos plugins
  // seguem o tema resolvido — nunca a preferência 'system'.
  const theme = useAppStore((state) => state.ui.theme);
  useEffect(() => {
    const paint = () => {
      const resolved = applyTheme(theme);
      if (isDesktop()) void engineApi.setTheme(resolved);
    };
    paint();
    return theme === 'system' ? watchSystemTheme(paint) : undefined;
  }, [theme]);

  const [sidebarW, setSidebarW] = useState(() => stored(SIDEBAR_KEY, SIDEBAR_DEFAULT));
  const [detailsH, setDetailsH] = useState(() => stored(DETAILS_KEY, DETAILS_DEFAULT));

  const sidebarWRef = useRef(sidebarW);
  const detailsHRef = useRef(detailsH);
  const sidebarTween = useRef(0);
  const detailsTween = useRef(0);
  const sidebarRemembered = useRef(Math.max(sidebarW, SIDEBAR_MIN));
  const detailsRemembered = useRef(Math.max(detailsH, DETAILS_MIN));
  const sidebarDragStart = useRef(0);
  const detailsDragStart = useRef(0);

  const sidebarP = progress(sidebarW, SIDEBAR_MIN, SIDEBAR_STRIP);
  const detailsP = progress(detailsH, DETAILS_MIN, DETAILS_STRIP);

  // persiste com debounce (localStorage por frame causaria travamento)
  useEffect(() => {
    const id = setTimeout(() => localStorage.setItem(SIDEBAR_KEY, String(Math.round(sidebarW))), 250);
    return () => clearTimeout(id);
  }, [sidebarW]);
  useEffect(() => {
    const id = setTimeout(() => localStorage.setItem(DETAILS_KEY, String(Math.round(detailsH))), 250);
    return () => clearTimeout(id);
  }, [detailsH]);
  useEffect(() => () => {
    cancelAnimationFrame(sidebarTween.current);
    cancelAnimationFrame(detailsTween.current);
  }, []);

  // Congela a renderização quando a janela não está à vista (minimizada, na
  // bandeja ou atrás de outra janela). O motor de torrents continua intacto:
  // só a pintura para, e as CSS animations pausam pela flag no <html>.
  useEffect(() => {
    const apply = () => {
      const hidden = document.hidden || !document.hasFocus();
      document.documentElement.dataset.windowHidden = hidden ? 'true' : 'false';
    };
    apply();
    document.addEventListener('visibilitychange', apply);
    window.addEventListener('focus', apply);
    window.addEventListener('blur', apply);
    return () => {
      document.removeEventListener('visibilitychange', apply);
      window.removeEventListener('focus', apply);
      window.removeEventListener('blur', apply);
    };
  }, []);

  const setSidebarSize = useCallback((w: number) => {
    sidebarWRef.current = w;
    setSidebarW(w);
  }, []);
  const setDetailsSize = useCallback((h: number) => {
    detailsHRef.current = h;
    setDetailsH(h);
  }, []);

  // anima o MESMO progresso que o arraste controla — sem snap, sem dois modos
  const animateSidebar = useCallback(
    (to: number) => {
      cancelAnimationFrame(sidebarTween.current);
      const from = sidebarWRef.current;
      const dist = Math.abs(to - from);
      if (dist < 0.5) return;
      const dur = clamp(dist * 1.5, 160, 360);
      const t0 = performance.now();
      const step = (now: number) => {
        const p = clamp((now - t0) / dur, 0, 1);
        setSidebarSize(from + (to - from) * ease(p));
        if (p < 1) sidebarTween.current = requestAnimationFrame(step);
      };
      sidebarTween.current = requestAnimationFrame(step);
    },
    [setSidebarSize],
  );
  const animateDetails = useCallback(
    (to: number) => {
      cancelAnimationFrame(detailsTween.current);
      const from = detailsHRef.current;
      const dist = Math.abs(to - from);
      if (dist < 0.5) return;
      const dur = clamp(dist * 1.5, 160, 360);
      const t0 = performance.now();
      const step = (now: number) => {
        const p = clamp((now - t0) / dur, 0, 1);
        setDetailsSize(from + (to - from) * ease(p));
        if (p < 1) detailsTween.current = requestAnimationFrame(step);
      };
      detailsTween.current = requestAnimationFrame(step);
    },
    [setDetailsSize],
  );

  const growSidebar = useCallback(
    (dx: number) => {
      cancelAnimationFrame(sidebarTween.current);
      setSidebarSize(clamp(sidebarWRef.current + dx, SIDEBAR_STRIP, SIDEBAR_MAX));
    },
    [setSidebarSize],
  );
  const growDetails = useCallback(
    (_dx: number, dy: number) => {
      cancelAnimationFrame(detailsTween.current);
      setDetailsSize(clamp(detailsHRef.current - dy, DETAILS_STRIP, DETAILS_MAX));
    },
    [setDetailsSize],
  );

  const sidebarCollapsed = sidebarP >= 0.999;
  const detailsCollapsed = detailsP >= 0.999;

  const toggleSidebar = useCallback(() => {
    animateSidebar(sidebarCollapsed ? Math.max(sidebarRemembered.current, SIDEBAR_MIN) : SIDEBAR_STRIP);
  }, [sidebarCollapsed, animateSidebar]);
  const toggleDetails = useCallback(() => {
    animateDetails(detailsCollapsed ? Math.max(detailsRemembered.current, DETAILS_MIN) : DETAILS_STRIP);
  }, [detailsCollapsed, animateDetails]);
  const resetSidebar = useCallback(() => animateSidebar(SIDEBAR_DEFAULT), [animateSidebar]);
  const resetDetails = useCallback(() => animateDetails(DETAILS_DEFAULT), [animateDetails]);

  // snapshot no início do gesto: lembrar a largura "antes de colapsar", não o mínimo atravessado
  const sidebarDragStartH = useCallback(() => {
    sidebarDragStart.current =
      sidebarWRef.current >= SIDEBAR_MIN ? sidebarWRef.current : sidebarRemembered.current;
  }, []);
  const sidebarDragEndH = useCallback(() => {
    const w = sidebarWRef.current;
    sidebarRemembered.current =
      w < SIDEBAR_MIN ? Math.max(sidebarDragStart.current, SIDEBAR_MIN) : w;
    // soltou no meio-termo → assenta suavemente no estado mais próximo (nunca para entre camadas)
    const p = progress(w, SIDEBAR_MIN, SIDEBAR_STRIP);
    animateSidebar(p >= 0.5 ? SIDEBAR_STRIP : sidebarRemembered.current);
  }, [animateSidebar]);
  const detailsDragStartH = useCallback(() => {
    detailsDragStart.current =
      detailsHRef.current >= DETAILS_MIN ? detailsHRef.current : detailsRemembered.current;
  }, []);
  const detailsDragEndH = useCallback(() => {
    const h = detailsHRef.current;
    detailsRemembered.current =
      h < DETAILS_MIN ? Math.max(detailsDragStart.current, DETAILS_MIN) : h;
    const p = progress(h, DETAILS_MIN, DETAILS_STRIP);
    animateDetails(p >= 0.5 ? DETAILS_STRIP : detailsRemembered.current);
  }, [animateDetails]);

  useEffect(() => {
    let cleanup: (() => void) | undefined;
    let disposed = false;

    void useAppStore
      .getState()
      .initialize()
      .then((stop) => {
        if (disposed) stop();
        else cleanup = stop;
      });

    return () => {
      disposed = true;
      cleanup?.();
    };
  }, []);

  const renderView = (id: ViewId): ReactNode =>
    id === 'plugins' ? (
      <PluginsPage />
    ) : (
      <>
        <TorrentList pluginActions={pluginMenu} uiActions={listToolbarUi} onPluginUi={onPluginUi} />
        <Splitter
          vertical={false}
          onDelta={growDetails}
          onReset={resetDetails}
          onToggle={toggleDetails}
          onDragStart={detailsDragStartH}
          onDragEnd={detailsDragEndH}
        />
        <DetailsPanel height={detailsH} progress={detailsP} onToggle={toggleDetails} />
      </>
    );

  return (
    <div
      className="flex h-full flex-col bg-shell text-fg"
      onContextMenu={(e) => e.preventDefault()}
    >
      <TopBar
        uiActions={searchToolbarUi}
        onUiAction={onPluginUi}
        appUpdate={appUpdate}
        onCheckAppUpdate={checkUpdate}
        onOpenAppUpdate={() => {
          void engineApi.installAppUpdate().catch((e) => {
            console.error('Falha ao instalar atualização:', e);
            setError(typeof e === 'string' ? e : (e instanceof Error ? e.message : t.updateInstallFailed));
          });
        }}
      />
      <div className="relative z-20 flex min-h-0 flex-1 px-3 pb-3 pt-1">
        <Sidebar width={sidebarW} progress={sidebarP} />
        <Splitter
          vertical
          onDelta={growSidebar}
          onReset={resetSidebar}
          onToggle={toggleSidebar}
          onDragStart={sidebarDragStartH}
          onDragEnd={sidebarDragEndH}
        />
        <main className="relative flex min-w-0 flex-1 flex-col overflow-hidden">
          {([0, 1] as const).map((slot) => {
            const id = xfade.slots[slot];
            if (id === null) return null;
            const isActive = slot === xfade.active;
            return (
              <div
                key={slot}
                className={
                  'absolute inset-0 flex min-h-0 flex-col' +
                  (isActive ? (fading ? ' page-in' : '') : ' page-out')
                }
                aria-hidden={isActive ? undefined : true}
                onAnimationEnd={isActive ? onEnterEnd : undefined}
              >
                {renderView(id)}
              </div>
            );
          })}
        </main>
      </div>
      <PluginHost panel={pluginPanel} onPanel={setPluginPanel} onMenu={setPluginMenu} onUi={setPluginUi} />
      <AddTorrentModal />
      <RemoveTorrentModal />
      <SettingsModal />
      <DropOverlay />
      <GlobalTooltip />

      {error && (
        <div className="fixed bottom-4 right-4 z-[60] flex max-w-md items-start gap-2.5 rounded-field border border-coral/30 bg-danger-wash px-3.5 py-3 shadow-modal">
          <AlertTriangle size={15} className="mt-0.5 shrink-0 text-coral" />
          <p className="flex-1 text-[12px] leading-relaxed text-red-ink">{error}</p>
          <button className="btn-icon !h-6 !w-6 shrink-0" onClick={dismissError} aria-label={t.closeNotice}>
            <X size={13} />
          </button>
        </div>
      )}
    </div>
  );
}
