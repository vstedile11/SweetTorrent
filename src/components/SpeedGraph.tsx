import { memo, useRef, useState } from 'react';
import { ArrowDown, ArrowUp } from 'lucide-react';
import { formatSpeed } from '../lib/format';
import { useAppStore } from '../store/appStore';
import { useT } from '../i18n/useT';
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

function areaPath(pts: Pt[], baseline: number): string {
  if (pts.length < 2) return '';
  const line = smoothPath(pts);
  const last = pts[pts.length - 1];
  const first = pts[0];
  return `${line} L${last.x.toFixed(1)},${baseline.toFixed(1)} L${first.x.toFixed(1)},${baseline.toFixed(1)} Z`;
}

interface Hover {
  i: number;
  x: number; // px dentro do gráfico
  yDown: number;
  yUp: number;
}

export function SpeedGraphComponent({ torrent }: { torrent: Torrent }) {
  const t = useT();
  const history = useAppStore((s) => s.speedHistory[torrent.infoHash] ?? EMPTY_HISTORY);
  const wrapRef = useRef<HTMLDivElement>(null);
  const [hover, setHover] = useState<Hover | null>(null);

  const max = Math.max(1024, ...history.map((p) => Math.max(p.down, p.up)));
  const peak = Math.max(0, ...history.map((p) => Math.max(p.down, p.up)));
  const last = history[history.length - 1];
  const active = last && (last.down > 0 || last.up > 0);

  const rangeStart = history[0]?.t ?? 0;
  const rangeEnd = history[history.length - 1]?.t ?? 1;
  const range = Math.max(1, rangeEnd - rangeStart);
  const toPoint = (value: number, time: number, index: number): Pt => {
    const x = history.length > 1 ? ((time - rangeStart) / range) * WIDTH : (index / Math.max(1, history.length - 1)) * WIDTH;
    const y = HEIGHT - PAD - (value / max) * (HEIGHT - PAD * 2);
    return { x, y };
  };

  const downPts = history.map((p, i) => toPoint(p.down, p.t, i));
  const upPts = history.map((p, i) => toPoint(p.up, p.t, i));
  const baseline = HEIGHT - PAD;

  const onMove = (e: React.MouseEvent<HTMLDivElement>) => {
    const el = wrapRef.current;
    if (!el || history.length === 0) return;
    const rect = el.getBoundingClientRect();
    const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
    const xSvg = ratio * WIDTH;
    // índice pelo X mais próximo (funciona com tempo real, não só índice)
    let i = 0;
    let best = Infinity;
    for (let k = 0; k < downPts.length; k++) {
      const d = Math.abs(downPts[k].x - xSvg);
      if (d < best) {
        best = d;
        i = k;
      }
    }
    setHover({ i, x: ratio * rect.width, yDown: (downPts[i].y / HEIGHT) * rect.height, yUp: (upPts[i].y / HEIGHT) * rect.height });
  };

  const hp = hover ? history[hover.i] : null;

  return (
    <div className="flex min-h-0 flex-1 flex-col rounded-card border border-line/70 bg-panel/35 p-4">
      <div className="mb-4 flex items-center justify-between gap-4">
        <div>
          <h3 className="text-[13px] font-medium text-[#e5e9ee]">{t.speedOverTime}</h3>
          <p className="mt-0.5 text-[11px] text-[var(--text-faint)]">
            {active ? t.peak(formatSpeed(peak)) : t.noTransferLastSeconds}
          </p>
        </div>
        <div className="flex items-center gap-4 text-[11px]">
          <span className="inline-flex items-center gap-1.5 text-[var(--text-muted)]">
            <span className="h-2 w-2 rounded-full bg-accent" /> {t.downloadLegend}
            <span className="font-medium tabular-nums text-[#eceff3]">{formatSpeed(torrent.downloadRate)}</span>
          </span>
          <span className="inline-flex items-center gap-1.5 text-[var(--text-muted)]">
            <span className="h-2 w-2 rounded-full bg-green" /> {t.uploadLegend}
            <span className="font-medium tabular-nums text-[#eceff3]">{formatSpeed(torrent.uploadRate)}</span>
          </span>
        </div>
      </div>

      <div
        ref={wrapRef}
        className="relative min-h-0 flex-1"
        onMouseMove={onMove}
        onMouseLeave={() => setHover(null)}
      >
        <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} className="h-full w-full" preserveAspectRatio="none">
          <defs>
            <linearGradient id="downFill" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="var(--accent)" stopOpacity="0.25" />
              <stop offset="100%" stopColor="var(--accent)" stopOpacity="0" />
            </linearGradient>
            <linearGradient id="upFill" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="var(--green)" stopOpacity="0.16" />
              <stop offset="100%" stopColor="var(--green)" stopOpacity="0" />
            </linearGradient>
          </defs>

          {[0.25, 0.5, 0.75].map((p) => {
            const y = PAD + (1 - p) * (HEIGHT - PAD * 2);
            return <line key={p} x1={0} y1={y} x2={WIDTH} y2={y} stroke="rgba(255,255,255,0.04)" />;
          })}
          <line x1={0} y1={baseline} x2={WIDTH} y2={baseline} stroke="rgba(255,255,255,0.06)" />

          {downPts.length > 1 && <path d={areaPath(downPts, baseline)} fill="url(#downFill)" />}
          {upPts.length > 1 && <path d={areaPath(upPts, baseline)} fill="url(#upFill)" />}
          {downPts.length > 1 && (
            <path d={smoothPath(downPts)} fill="none" stroke="var(--accent)" strokeWidth="2" vectorEffect="non-scaling-stroke" />
          )}
          {upPts.length > 1 && (
            <path d={smoothPath(upPts)} fill="none" stroke="var(--green)" strokeWidth="2" vectorEffect="non-scaling-stroke" />
          )}

          {hover && (
            <line
              x1={downPts[hover.i]?.x ?? hover.x}
              y1={PAD}
              x2={downPts[hover.i]?.x ?? hover.x}
              y2={baseline}
              stroke="rgba(255,255,255,0.12)"
              strokeDasharray="3 3"
              vectorEffect="non-scaling-stroke"
            />
          )}

          {/* último ponto em destaque */}
          {downPts.length > 0 && !hover && (
            <circle cx={downPts[downPts.length - 1].x} cy={downPts[downPts.length - 1].y} r="2.5" fill="var(--accent)" />
          )}
          {upPts.length > 0 && !hover && (
            <circle cx={upPts[upPts.length - 1].x} cy={upPts[upPts.length - 1].y} r="2.5" fill="var(--green)" />
          )}
        </svg>

        {hover && hp && (
          <>
            <div className="pointer-events-none absolute top-0 bottom-0 w-px bg-white/10" style={{ left: hover.x }} />
            <div
              className="pointer-events-none absolute h-2.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-accent bg-[#151922]"
              style={{ left: hover.x, top: hover.yDown }}
            />
            <div
              className="pointer-events-none absolute h-2.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-green bg-[#151922]"
              style={{ left: hover.x, top: hover.yUp }}
            />
            <div
              className="pointer-events-none absolute -top-1 z-10 -translate-x-1/2 -translate-y-full whitespace-nowrap rounded-lg border border-line bg-panel-2/95 px-2.5 py-1.5 text-[10.5px] shadow-lift backdrop-blur"
              style={{ left: hover.x, marginLeft: hover.x < 70 ? 50 : hover.x > (wrapRef.current?.clientWidth ?? 300) - 70 ? -50 : 0 }}
            >
              <div className="flex items-center gap-1.5 tabular-nums">
                <ArrowDown size={11} className="text-accent" />
                <span className="text-[var(--text-muted)]">{t.downloadLegend}</span>
                <span className="font-medium text-[#eceff3]">{formatSpeed(hp.down)}</span>
              </div>
              <div className="mt-0.5 flex items-center gap-1.5 tabular-nums">
                <ArrowUp size={11} className="text-green" />
                <span className="text-[var(--text-muted)]">{t.uploadLegend}</span>
                <span className="font-medium text-[#eceff3]">{formatSpeed(hp.up)}</span>
              </div>
            </div>
          </>
        )}

        {history.length < 2 && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <div className="text-center">
              <p className="text-[12px] text-[var(--text-muted)]">{t.noSpeedDataYet}</p>
              <p className="mt-1 text-[11px] text-[var(--text-faint)]">
                {t.speedGraphHint}
              </p>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

export const SpeedGraph = memo(SpeedGraphComponent);
