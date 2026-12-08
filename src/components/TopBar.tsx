import { useEffect, useRef, useState } from 'react';
import { Search, Minus, Square, Copy, X, ArrowDown, ArrowUp, Globe, Plug, Power } from 'lucide-react';
import { ShieldPulse } from './icons/ShieldPulse';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { getVersion } from '@tauri-apps/api/app';
import { useAppStore } from '../store/appStore';
import { formatSpeed } from '../lib/format';
import type { PluginUiContribution } from '../lib/plugins';
import type { AppUpdateInfo } from '../lib/engine';
import { useT } from '../i18n/useT';

const SLOT_ICONS: Record<string, typeof Plug> = {
  // 'shield' é o glifo do IP Guardian: escudo com pulso, não o com check
  shield: ShieldPulse,
  globe: Globe,
  power: Power,
};

const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

/* ── matriz de LEDs da pílula de velocidade ──────────────────────────────
   Chuva de tiles: metade esquerda lilás (download), direita verde (upload).
   Velocidade, densidade e brilho escalam com a banda (escala log), com
   rampa suavizada entre os snapshots de 1s do motor. */

const CELL = 5; // passo do ladrilho (3px tile + 1px junta)
const TILE = 4;
const DOWN_RGB: [number, number, number] = [167, 139, 250];
const UP_RGB: [number, number, number] = [62, 207, 106];
const DOWN_RGB_CSS = '167,139,250';
const UP_RGB_CSS = '62,207,106';

/* A matriz é desenhada com taxa de quadros fixa (~20/s) em vez de seguir o
   monitor: a chuva é lenta e o olho não distingue. A cada 3º quadro não há
   pintura nenhuma, então o compositor do WebView fica ocioso no meio. */
const FRAME_MS = 50;

function bandLevel(bytesPerSec: number): number {
  const kb = bytesPerSec / 1024;
  return Math.min(1, Math.log10(1 + kb) / 4);
}

function SpeedMatrix({ ratesRef }: { ratesRef: React.MutableRefObject<{ down: number; up: number; gain: number }> }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const dpr = Math.max(1, window.devicePixelRatio || 1);

    let w = 0;
    let h = 0;
    let cols = 0;
    let rows = 0;
    const resize = () => {
      const r = canvas.getBoundingClientRect();
      w = Math.max(1, Math.floor(r.width));
      h = Math.max(1, Math.floor(r.height));
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      cols = Math.ceil(w / CELL);
      rows = Math.ceil(h / CELL);
    };
    resize();
    const ro = new ResizeObserver(resize);
    ro.observe(canvas);

    type Drop = { y: number; v: number; len: number };
    const drops: Drop[] = [];
    let spark: { x: number; y: number; a: number; down: boolean }[] = [];
    const spawn = (up: boolean): Drop => ({
      y: up ? rows + Math.random() * rows * 3 : -Math.random() * rows * 3,
      v: 0.25 + Math.random() * 0.75,
      len: 3 + Math.floor(Math.random() * 5),
    });

    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    let lvlDown = 0;
    let lvlUp = 0;
    // relógio do último quadro + qual caminho de desenho foi usado
    const last = { raf: performance.now(), style: '' as 'pixels' | 'css' | '' };
    let raf = 0;

    /* Camada de desenho: primeiro tentamos montar o quadro num buffer de
       pixels (uma única escrita por quadro em vez de centenas de fillRect).
       Se algo não estiver disponível, a matriz continua com o desenho direto
       — nunca fica em branco por causa disso. */
    const usePixels = typeof ImageData === 'function' && w > 0 && h > 0;
    let image: ImageData | null = null;
    const ctxPixels = () => {
      if (!usePixels) return null;
      if (!image || image.width !== w || image.height !== h) image = new ImageData(w, h);
      return image;
    };

    const tile = (cx: number, cy: number, rgb: string, a: number) => {
      ctx.fillStyle = 'rgba(' + rgb + ',' + a.toFixed(3) + ')';
      ctx.fillRect(cx * CELL + 0.5, cy * CELL + 0.5, TILE, TILE);
    };

    const paint = (dt: number) => {
      const gain = ratesRef.current.gain;
      const mid = w / 2;
      const img = ctxPixels();
      if (img) {
        const px = img.data;
        px.fill(0);
        for (let c = 0; c < cols; c++) {
          const isDown = c * CELL < mid;
          const lvl = isDown ? lvlDown : lvlUp;
          let d = drops[c];
          if (!d) d = drops[c] = spawn(!isDown);
          const dir = isDown ? 1 : -1; // download cai, upload sobe
          d.y += dir * (0.02 + 0.38 * lvl) * d.v * dt;
          const head = Math.floor(d.y);
          for (let i = 0; i < d.len; i++) {
            const y = head - dir * i;
            if (y < 0 || y >= rows) continue;
            const rr = isDown ? DOWN_RGB[0] : UP_RGB[0];
            const gg = isDown ? DOWN_RGB[1] : UP_RGB[1];
            const bb = isDown ? DOWN_RGB[2] : UP_RGB[2];
            const alpha = 255 * Math.min(1, (0.05 + 0.42 * lvl) * gain * (1 - i / d.len));
            const x0 = Math.floor(c * CELL + 0.5);
            const y0 = Math.floor(y * CELL + 0.5);
            for (let yy = y0; yy < y0 + TILE && yy < h; yy++) {
              for (let xx = x0; xx < x0 + TILE && xx < w; xx++) {
                const idx = (yy * w + xx) * 4;
                px[idx] = rr;
                px[idx + 1] = gg;
                px[idx + 2] = bb;
                if (alpha > px[idx + 3]) px[idx + 3] = alpha;
              }
            }
          }
          const exited = isDown ? head - d.len > rows : head + d.len < 0;
          if (exited && Math.random() < 0.3 + 0.7 * lvl) drops[c] = spawn(!isDown);
        }
        // sparkles independentes: cada metade só cintila conforme a própria taxa
        const half = Math.floor(cols / 2);
        const spawnSpark = (isDown: boolean, lvl: number) => {
          if (Math.random() < 0.04 + 0.5 * lvl) {
            const cMin = isDown ? 0 : half;
            const cMax = isDown ? half : cols;
            spark.push({
              x: cMin + ((Math.random() * (cMax - cMin)) | 0),
              y: (Math.random() * rows) | 0,
              a: (0.12 + 0.4 * Math.random() * lvl) * gain,
              down: isDown,
            });
          }
        };
        spawnSpark(true, lvlDown);
        spawnSpark(false, lvlUp);
        spark = spark.filter((s) => (s.a *= 0.9) > 0.02);
        for (const s of spark) {
          const rgb = s.down ? DOWN_RGB : UP_RGB;
          const alpha = 255 * Math.min(1, s.a);
          const x0 = Math.floor(s.x * CELL + 0.5);
          const y0 = Math.floor(s.y * CELL + 0.5);
          for (let yy = y0; yy < y0 + TILE && yy < h; yy++) {
            for (let xx = x0; xx < x0 + TILE && xx < w; xx++) {
              const idx = (yy * w + xx) * 4;
              px[idx] = rgb[0];
              px[idx + 1] = rgb[1];
              px[idx + 2] = rgb[2];
              if (alpha > px[idx + 3]) px[idx + 3] = alpha;
            }
          }
        }
        ctx.putImageData(img, 0, 0);
        last.style = 'pixels';
        return;
      }
      ctx.clearRect(0, 0, w, h);
      for (let c = 0; c < cols; c++) {
        const isDown = c * CELL < mid;
        const lvl = isDown ? lvlDown : lvlUp;
        const rgb = isDown ? DOWN_RGB_CSS : UP_RGB_CSS;
        let d = drops[c];
        if (!d) d = drops[c] = spawn(!isDown);
        const dir = isDown ? 1 : -1;
        d.y += dir * (0.02 + 0.38 * lvl) * d.v * dt;
        const head = Math.floor(d.y);
        for (let i = 0; i < d.len; i++) {
          const y = head - dir * i;
          if (y < 0 || y >= rows) continue;
          tile(c, y, rgb, (0.05 + 0.42 * lvl) * gain * (1 - i / d.len));
        }
        const exited = isDown ? head - d.len > rows : head + d.len < 0;
        if (exited && Math.random() < 0.3 + 0.7 * lvl) drops[c] = spawn(!isDown);
      }
      const half = Math.floor(cols / 2);
      const spawnSpark = (isDown: boolean, lvl: number) => {
        if (Math.random() < 0.04 + 0.5 * lvl) {
          const cMin = isDown ? 0 : half;
          const cMax = isDown ? half : cols;
          spark.push({
            x: cMin + ((Math.random() * (cMax - cMin)) | 0),
            y: (Math.random() * rows) | 0,
            a: (0.12 + 0.4 * Math.random() * lvl) * gain,
            down: isDown,
          });
        }
      };
      spawnSpark(true, lvlDown);
      spawnSpark(false, lvlUp);
      spark = spark.filter((s) => (s.a *= 0.9) > 0.02);
      for (const s of spark) tile(s.x, s.y, s.down ? DOWN_RGB_CSS : UP_RGB_CSS, s.a);
      last.style = 'css';
    };

    /* Congela a pintura quando a janela não está à vista. O motor de torrents
       continua intacto; só a animação para. O primeiro quadro sempre sai,
       para a pílula nunca aparecer vazia. */
    let frozen = false;
    let painted = false;
    const setFrozen = (on: boolean) => {
      const next = on && painted;
      if (frozen === next) return;
      frozen = next;
      if (frozen) {
        cancelAnimationFrame(raf);
        raf = 0;
      } else if (!reduced) {
        last.raf = performance.now();
        raf = requestAnimationFrame(tick);
      }
    };
    const isHidden = () => document.hidden === true || document.hasFocus() !== true;
    const onVisibility = () => setFrozen(isHidden());
    document.addEventListener('visibilitychange', onVisibility);
    window.addEventListener('focus', onVisibility);
    window.addEventListener('blur', onVisibility);

    let nextPaint = 0;
    const tick = (now: number) => {
      raf = 0;
      if (frozen) return;
      // relógio interno segue o tempo real decorrido, mesmo com quadros pulados
      const dt = Math.min(200, now - last.raf) / 16.7;
      last.raf = now;
      // rampa suave até o nível real (snapshots chegam a cada 1s)
      lvlDown += (bandLevel(ratesRef.current.down) - lvlDown) * 0.045 * dt;
      lvlUp += (bandLevel(ratesRef.current.up) - lvlUp) * 0.045 * dt;
      // desenha a ~20/s: a chuva é lenta e o olho não pede mais
      if (now >= nextPaint) {
        nextPaint = now + FRAME_MS;
        paint(dt);
        painted = true;
      }
      raf = requestAnimationFrame(tick);
    };

    lvlDown = bandLevel(ratesRef.current.down);
    lvlUp = bandLevel(ratesRef.current.up);
    paint(16);
    painted = true;
    if (!reduced) {
      last.raf = performance.now();
      raf = requestAnimationFrame(tick);
    }

    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
      document.removeEventListener('visibilitychange', onVisibility);
      window.removeEventListener('focus', onVisibility);
      window.removeEventListener('blur', onVisibility);
    };
  }, [ratesRef]);

  return <canvas ref={canvasRef} aria-hidden className="absolute inset-0 h-full w-full rounded-full" style={{ filter: 'blur(0.65px)' }} />;
}

function SearchPillBar({
  uiActions = [],
  onUiAction,
}: {
  uiActions?: PluginUiContribution[];
  onUiAction?: (contrib: PluginUiContribution, rect: DOMRect) => void;
}) {
  const search = useAppStore((s) => s.search);
  const setSearch = useAppStore((s) => s.setSearch);
  const stats = useAppStore((s) => s.stats);
  const ui = useAppStore((s) => s.ui);
  const t = useT();

  const ratesRef = useRef({ down: 0, up: 0, gain: 1 });
  ratesRef.current = { down: stats.downloadRate, up: stats.uploadRate, gain: ui.ledBrightness };

  return (
    <div className="flex items-center gap-1.5">
    <div className="flex h-9 w-[520px] max-w-full items-center gap-2 whitespace-nowrap rounded-full border border-white/[0.07] bg-panel-2/90 pl-3 pr-1 shadow-lift backdrop-blur transition-colors focus-within:border-accent/45">
      <Search size={14} className="shrink-0 text-[var(--text-faint)]" />
      <input
        value={search}
        onChange={(e) => setSearch(e.target.value)}
        placeholder={t.searchTorrents}
        className="no-focus-ring h-full min-w-0 flex-1 bg-transparent text-[13px] text-[var(--text)] outline-none placeholder:text-[var(--text-faint)]"
      />

      {/* pílula de velocidades unida à direita da busca */}
      <div
        data-tip={t.globalSpeedsTip}
        className="relative flex h-7 shrink-0 items-center gap-2 overflow-hidden whitespace-nowrap rounded-full bg-panel-3/90 px-2.5 text-[11px] tabular-nums ring-1 ring-white/[0.05]"
      >
        {ui.leds && <SpeedMatrix ratesRef={ratesRef} />}
        {/* faixa suave que afunda atrás do texto e dissolve os LEDs ali em blur */}
        {ui.leds && (
          <div
          className="pointer-events-none absolute inset-x-0 top-1/2 h-6 -translate-y-1/2 bg-gradient-to-b from-transparent via-panel-2/85 to-transparent"
          style={{
            backdropFilter: 'blur(5.6px)',
            WebkitBackdropFilter: 'blur(5.6px)',
            maskImage: 'linear-gradient(to bottom, transparent, black 30%, black 70%, transparent)',
            WebkitMaskImage: 'linear-gradient(to bottom, transparent, black 30%, black 70%, transparent)',
          }}
          />
        )}
        <span className="speed-reading relative z-10 flex items-center gap-0.5 text-[#eef1f4]">
          <ArrowDown size={11} className="text-accent" />
          <span className="min-w-[52px] whitespace-nowrap text-right">{formatSpeed(stats.downloadRate)}</span>
        </span>
        <span className="relative z-10 h-3 w-px bg-white/10" />
        <span className="speed-reading relative z-10 flex items-center gap-0.5 text-[#eef1f4]">
          <ArrowUp size={11} className="text-green" />
          <span className="min-w-[52px] whitespace-nowrap text-right">{formatSpeed(stats.uploadRate)}</span>
        </span>
      </div>
    </div>
      {/* botões que os plugins adicionam ao lado da busca (slot 'search-toolbar') */}
      {uiActions.map((contrib) => {
        const Icon = SLOT_ICONS[contrib.icon] ?? Plug;
        const tone =
          contrib.state === 'active'
            ? ' ui-slot-on'
            : contrib.state === 'alert'
              ? ' ui-slot-alert'
              : contrib.state === 'danger'
                ? ' ui-slot-danger'
                : '';
        return (
          <button
            key={contrib.pluginId + ':' + contrib.id}
            className={`btn-icon ui-slot-btn${tone}${contrib.text ? ' ui-slot-wide' : ''}`}
            data-plugin-ui={contrib.pluginId + ':' + contrib.id}
            data-tip={contrib.label}
            aria-label={contrib.label}
            onClick={(event) => onUiAction?.(contrib, event.currentTarget.getBoundingClientRect())}
          >
            <Icon size={15} />
            {contrib.text ? <span className='text-[11px] font-semibold tabular-nums'>{contrib.text}</span> : null}
          </button>
        );
      })}
    </div>
  );
}

function WindowControls() {
  const t = useT();
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauri) return;
    const win = getCurrentWindow();
    let unlisten: (() => void) | undefined;
    let disposed = false;

    win.isMaximized().then((m) => !disposed && setMaximized(m)).catch(() => {});
    win
      .listen('tauri://resize', () => {
        win.isMaximized().then(setMaximized).catch(() => {});
      })
      .then((u) => (disposed ? u() : (unlisten = u)));

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const btn =
    'flex h-8 w-[46px] items-center justify-center rounded-lg text-[#98a1ac] transition-colors duration-100 hover:bg-panel-3 hover:text-white';

  return (
    <div className="flex items-center gap-0.5">
      <button
        className={btn}
        data-tip={t.minimize}
        aria-label={t.minimize}
        onClick={() => isTauri && getCurrentWindow().minimize()}
      >
        <Minus size={14} />
      </button>
      <button
        className={btn}
        data-tip={maximized ? t.restore : t.maximize}
        aria-label={maximized ? t.restore : t.maximize}
        onClick={() => isTauri && getCurrentWindow().toggleMaximize()}
      >
        {maximized ? <Copy size={12} /> : <Square size={12} />}
      </button>
      <button
        className={`${btn} hover:bg-[#c42b1c] hover:text-white`}
        data-tip={t.close}
        aria-label={t.close}
        onClick={() => isTauri && getCurrentWindow().close()}
      >
        <X size={14} />
      </button>
    </div>
  );
}

export function TopBar({
  uiActions = [],
  onUiAction,
  appUpdate,
  onOpenAppUpdate,
  onCheckAppUpdate,
}: {
  uiActions?: PluginUiContribution[];
  onUiAction?: (contrib: PluginUiContribution, rect: DOMRect) => void;
  appUpdate?: AppUpdateInfo | null;
  onOpenAppUpdate?: () => void;
  onCheckAppUpdate?: () => Promise<void>;
}) {
  const t = useT();
  // versão real do app (tauri.conf.json — a mesma que o updater compara)
  const [version, setVersion] = useState('');
  const [checking, setChecking] = useState(false);
  useEffect(() => {
    if (!isTauri) return;
    void getVersion()
      .then((v: string) => setVersion(`v${v}`))
      .catch(() => {
        /* sem versão: melhor nada que número errado */
      });
  }, []);
  const hasUpdate = !!appUpdate?.update_available;
  const badgeTip = hasUpdate
    ? t.updateAvailableTitle(appUpdate.latest_version, appUpdate.current_version)
    : version
      ? `${t.upToDate} — ${t.clickToRecheck}`
      : undefined;
  return (
    <header
      data-tauri-drag-region
      className="relative flex h-12 shrink-0 select-none items-center gap-4 pl-3 pr-1.5"
    >
      <div data-tauri-drag-region className="flex w-[224px] shrink-0 items-center gap-2.5 pl-1">
        <img src="/logo.png" alt="SweetTorrent" className="h-7 w-7 rounded-md" draggable={false} />
        <span data-tauri-drag-region className="text-[14px] font-semibold tracking-tight text-white">
          SweetTorrent
        </span>
        {/* badge de versão interativo: normal = pílula discreta com re-check;
            update disponível = pílula roxa que instala ao clique */}
        {version || hasUpdate ? (
          <button
            type='button'
            data-tip={badgeTip}
            aria-label={badgeTip}
            disabled={checking}
            onClick={() => {
              if (hasUpdate && onOpenAppUpdate) {
                onOpenAppUpdate();
                return;
              }
              if (!onCheckAppUpdate) return;
              setChecking(true);
              void onCheckAppUpdate().finally(() => setChecking(false));
            }}
            className={
              'h-[18px] shrink-0 rounded-full px-2 text-[9.5px] font-medium tabular-nums tracking-wide transition-all duration-150 focus:outline-none ' +
              (hasUpdate
                ? 'bg-accent-strong text-white hover:brightness-110'
                : 'bg-[#1F1F27] text-[#79839a] hover:bg-[#272730] hover:text-[var(--text-muted)]') +
              (checking ? ' opacity-60' : '')
            }
          >
            {hasUpdate ? t.updateAvailablePill(appUpdate.latest_version) : version}
          </button>
        ) : null}
      </div>

      {/* barra de busca + pílula, centralizada na janela */}
      <div className="pointer-events-none absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2">
        <div className="pointer-events-auto">
          <SearchPillBar uiActions={uiActions} onUiAction={onUiAction} />
        </div>
      </div>

      <div className="ml-auto flex items-center gap-2">
        {isTauri && <WindowControls />}
      </div>
    </header>
  );
}