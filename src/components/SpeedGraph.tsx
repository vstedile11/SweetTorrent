import { memo, useRef, useState } from 'react';
import { ArrowDown, ArrowUp } from 'lucide-react';
import { formatSpeed } from '../lib/format';
import { useAppStore } from '../store/appStore';
import type { Torrent } from '../lib/types';

const WIDTH = 600;
const HEIGHT = 140;
const PAD = 10;
const EMPTY_HISTORY: { t: number; down: number; up: number }[] = [];

interface Pt {
  x: number;
  y: number;
}

/** Catmull-Rom → curvas Bézier cúbicas: linha contínua e arredondada. */
function smoothPath(pts: Pt[]): string {
  if (pts.length < 2) return '';
  let d = `M${pts[0].x.toFixed(1)},${pts[0].y.toFixed(1)}`;
  for (let i = 0; i < pts.length - 1; i++) {
    const p0 = pts[Math.max(0, i - 1)];
    const p1 = pts[i];
    const p2 = pts[i + 1];
    const p3 = pts[Math.min(pts.length - 1, i + 2)];
    const c1x = p1.x + (p2.x - p0.x) / 6;
    const c1y = p1.y + (p2.y - p0.y) / 6;
    const c2x = p2.x - (p3.x - p1.x) / 6;
    const c2y = p2.y - (p3.y - p1.y) / 6;
    d +=
      ` C${c1x.toFixed(1)},${c1y.toFixed(1)}` +
      ` ${c2x.toFixed(1)},${c2y.toFixed(1)}` +
      ` ${p2.x.toFixed(1)},${p2.y.toFixed(1)}`;
  }
  return d;
}

function toPoints(
  points: { t: number; down: number; up: number }[],
  key: 'down' | 'up',
  max: number,
): Pt[] {
  if (points.length < 2) return [];
  // x com respiro nas laterais (PAD) para os pontos de "agora" não serem cortados
  return points.map((point, index) => ({
    x: PAD + (index / (points.length - 1)) * (WIDTH - PAD * 2),
    y: HEIGHT - PAD - (Math.min(1, point[key] / max) * (HEIGHT - PAD * 2)),
  }));
}

function SpeedGraphComponent({ torrent }: { torrent: Torrent }) {
  const history = useAppStore((s) => s.speedHistory[torrent.infoHash] ?? EMPTY_HISTORY);
  const points = history.slice(-120);
  const max = Math.max(1, ...points.map((point) => Math.max(point.down, point.up))) * 1.12;
  const hasSamples = points.length >= 2;
  const downloading = points.some((point) => point.down > 0);
  const uploading = points.some((point) => point.up > 0);
  const [hover, setHover] = useState<number | null>(null); // índice do ponto sob o mouse
  const boxRef = useRef<HTMLDivElement>(null);
  const tipRef = useRef<HTMLSpanElement>(null);

  const downPts = toPoints(points, 'down', max);
  const upPts = toPoints(points, 'up', max);
  const downLine = smoothPath(downPts);
  const upLine = smoothPath(upPts);
  const areaFor = (pts: Pt[], line: string) =>
    line
      ? line +
        ` L${pts[pts.length - 1].x.toFixed(1)},${HEIGHT}` +
        ` L${pts[0].x.toFixed(1)},${HEIGHT} Z`
      : '';
  const lastDown = downPts[downPts.length - 1];
  const lastUp = upPts[upPts.length - 1];

  // ── geometria do hover ──
  const n = points.length;
  const xForIndex = (i: number) => PAD + (i / Math.max(1, n - 1)) * (WIDTH - PAD * 2);
  const yForValue = (v: number) => HEIGHT - PAD - Math.min(1, v / max) * (HEIGHT - PAD * 2);
  const onHoverMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (n < 2) return;
    const r = e.currentTarget.getBoundingClientRect();
    const xvb = ((e.clientX - r.left) / r.width) * WIDTH; // px → espaço do viewBox
    const f = Math.min(1, Math.max(0, (xvb - PAD) / (WIDTH - PAD * 2)));
    setHover(Math.round(f * (n - 1)));
  };
  const hp = hover !== null && hover < n ? points[hover] : null;

  return (
    <div className="flex h-full flex-col">
      <div className="mb-2 flex items-center gap-4 text-[11px]">
        <span className="flex items-center gap-1 tabular-nums text-[var(--text-muted)]">
          <ArrowDown size={11} className="text-accent" />
          <span className={torrent.downloadRate > 0 ? 'text-accent' : ''}>{formatSpeed(torrent.downloadRate)}</span>
        </span>
        <span className="flex items-center gap-1 tabular-nums text-[var(--text-muted)]">
          <ArrowUp size={11} className="text-green" />
          <span className={torrent.uploadRate > 0 ? 'text-green' : ''}>{formatSpeed(torrent.uploadRate)}</span>
        </span>
        <div className="ml-auto flex items-center gap-1.5">
          <span className="flex items-center gap-1.5 rounded-full bg-panel-3/80 px-2 py-[3px] text-[10px] text-[var(--text-muted)] ring-1 ring-white/[0.05]">
            <span className="h-[2.5px] w-3.5 rounded-full bg-accent shadow-[0_0_5px_rgba(167,139,250,0.8)]" />
            Download
          </span>
          <span className="flex items-center gap-1.5 rounded-full bg-panel-3/80 px-2 py-[3px] text-[10px] text-[var(--text-muted)] ring-1 ring-white/[0.05]">
            <span className="h-[2.5px] w-3.5 rounded-full bg-green shadow-[0_0_5px_rgba(62,207,106,0.8)]" />
            Upload
          </span>
        </div>
      </div>

      {hasSamples ? (
        <div
          ref={boxRef}
          className="relative min-h-0 flex-1 overflow-hidden rounded-field border border-line bg-[#101319]"
          onMouseMove={onHoverMove}
          onMouseLeave={() => setHover(null)}
        >
          <svg
            viewBox={'0 0 ' + WIDTH + ' ' + HEIGHT}
            preserveAspectRatio="none"
            className="h-full w-full"
            role="img"
            aria-label="Velocidade de download e upload ao longo do tempo"
          >
            <defs>
              <linearGradient id="sg-down" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor="#a78bfa" stopOpacity="0.26" />
                <stop offset="100%" stopColor="#a78bfa" stopOpacity="0.02" />
              </linearGradient>
              <linearGradient id="sg-up" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor="#3ecf6a" stopOpacity="0.22" />
                <stop offset="100%" stopColor="#3ecf6a" stopOpacity="0.02" />
              </linearGradient>
              <filter id="sg-glow" x="-50%" y="-50%" width="200%" height="200%">
                <feGaussianBlur stdDeviation="3.2" result="b" />
                <feMerge>
                  <feMergeNode in="b" />
                  <feMergeNode in="SourceGraphic" />
                </feMerge>
              </filter>
            </defs>

            {[0.25, 0.5, 0.75].map((fraction) => (
              <line
                key={fraction}
                x1={0}
                x2={WIDTH}
                y1={HEIGHT * fraction}
                y2={HEIGHT * fraction}
                stroke="rgba(255,255,255,0.045)"
                strokeWidth={1}
                vectorEffect="non-scaling-stroke"
              />
            ))}

            <path d={areaFor(upPts, upLine)} fill="url(#sg-up)" />
            <path d={areaFor(downPts, downLine)} fill="url(#sg-down)" />

            <path
              d={upLine}
              fill="none"
              stroke="#3ecf6a"
              strokeWidth={1.8}
              strokeLinecap="round"
              strokeLinejoin="round"
              vectorEffect="non-scaling-stroke"
            />
            <path
              d={downLine}
              fill="none"
              stroke="#a78bfa"
              strokeWidth={2}
              strokeLinecap="round"
              strokeLinejoin="round"
              vectorEffect="non-scaling-stroke"
              filter="url(#sg-glow)"
            />

          </svg>

          {/* ponto "agora": HTML para ficar redondo de verdade (o SVG distorce com preserveAspectRatio=none) */}
          {lastUp ? (
            <span
              className="pointer-events-none absolute h-[5px] w-[5px] -translate-x-1/2 -translate-y-1/2 rounded-full bg-green shadow-[0_0_6px_rgba(62,207,106,0.9)]"
              style={{ left: (lastUp.x / WIDTH) * 100 + '%', top: (lastUp.y / HEIGHT) * 100 + '%' }}
            />
          ) : null}
          {lastDown ? (
            <span
              className="pointer-events-none absolute flex h-[9px] w-[9px] -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-accent shadow-[0_0_9px_rgba(167,139,250,1)]"
              style={{ left: (lastDown.x / WIDTH) * 100 + '%', top: (lastDown.y / HEIGHT) * 100 + '%' }}
            >
              <span className="h-[3.5px] w-[3.5px] rounded-full bg-[#ece6fe]" />
            </span>
          ) : null}

          {/* guia + marcadores + tooltip de hover */}
          {hp && hover !== null ? (
            <>
              <span
                className="pointer-events-none absolute bottom-0 top-0 w-px bg-white/15"
                style={{ left: (xForIndex(hover) / WIDTH) * 100 + '%' }}
              />
              <span
                className="pointer-events-none absolute h-[5px] w-[5px] -translate-x-1/2 -translate-y-1/2 rounded-full bg-accent shadow-[0_0_6px_rgba(167,139,250,0.9)]"
                style={{ left: (xForIndex(hover) / WIDTH) * 100 + '%', top: (yForValue(hp.down) / HEIGHT) * 100 + '%' }}
              />
              <span
                className="pointer-events-none absolute h-[5px] w-[5px] -translate-x-1/2 -translate-y-1/2 rounded-full bg-green"
                style={{ left: (xForIndex(hover) / WIDTH) * 100 + '%', top: (yForValue(hp.up) / HEIGHT) * 100 + '%' }}
              />
              <span
                ref={tipRef}
                className="pointer-events-none absolute flex items-center gap-2 whitespace-nowrap rounded-md border border-line bg-panel-3/95 px-2 py-1 text-[10px] tabular-nums shadow-lift"
                style={(() => {
                  const yPct = (Math.min(yForValue(hp.down), yForValue(hp.up)) / HEIGHT) * 100;
                  const below = yPct < 26; // ponto perto do topo → tooltip vira para baixo
                  // segue o mouse 1:1 até a caixa encostar na parede (limite = largura real, não % fixa)
                  const cw = boxRef.current?.clientWidth ?? 320;
                  const tw = tipRef.current?.offsetWidth ?? 150;
                  const xPx = (xForIndex(hover) / WIDTH) * cw;
                  const left = Math.min(cw - tw - 4, Math.max(4, xPx - tw / 2));
                  return {
                    left: left + 'px',
                    top: yPct + '%',
                    transform: below ? 'translateY(16px)' : 'translateY(calc(-100% - 12px))',
                  };
                })()}
              >
                <span className="text-[var(--text-faint)]">
                  {new Date(hp.t).toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit', second: '2-digit' })}
                </span>
                <span className="flex items-center gap-0.5 text-accent">
                  <ArrowDown size={9} />
                  {formatSpeed(hp.down)}
                </span>
                <span className="flex items-center gap-0.5 text-green">
                  <ArrowUp size={9} />
                  {formatSpeed(hp.up)}
                </span>
              </span>
            </>
          ) : null}

          <span className="pointer-events-none absolute left-2 top-1.5 text-[10px] tabular-nums text-[var(--text-faint)]">
            pico {formatSpeed(max)}
          </span>
          {!downloading && !uploading && (
            <span className="pointer-events-none absolute inset-0 flex items-center justify-center text-[10.5px] text-[var(--text-faint)]">
              Sem transferência nos últimos segundos
            </span>
          )}
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center rounded-field border border-dashed border-line text-center">
          <span className="text-[12px] font-medium text-[var(--text-muted)]">Sem dados de velocidade ainda</span>
          <span className="mt-1 max-w-md px-6 text-[11px] leading-relaxed text-[var(--text-faint)]">
            O gráfico começa quando este torrent transfere dados. Cada ponto é uma leitura real do motor, uma por segundo.
          </span>
        </div>
      )}
    </div>
  );
}

export const SpeedGraph = memo(SpeedGraphComponent);
