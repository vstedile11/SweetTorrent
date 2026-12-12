import { memo, useEffect, useState } from 'react';
import { Info, HardDrive, Users, Radio, Activity, Copy, Check, CheckSquare, Square, X, ChevronUp, ArrowDown, ArrowUp, FolderInput, Download } from 'lucide-react';
import { useAppStore } from '../store/appStore';
import { engineApi } from '../lib/engine';
import { formatBytes, formatSpeed, formatEta, formatDate, formatPercent, statusTone } from '../lib/format';
import { SpeedGraph } from './SpeedGraph';
import type { PieceMap, Torrent, TorrentDetails, TorrentFile } from '../lib/types';
import { useT, useLocale } from '../i18n/useT';
import { clampRatio } from './SettingsModal';

// easing "emphasized decelerate" do Material — igual ao da sidebar

type Tab = 'overview' | 'files' | 'peers' | 'trackers' | 'speed';

const EMPTY_PIECE_MAP: PieceMap = {
  totalPieces: 0,
  pieces: [],
  have: [],
  sources: [],
  common: [],
  downloadedBucket: [],
  pieceBytes: [],
};

/**
 * Arquivos, trackers e mapa de peças saem do snapshot de 1 s (carregar isso
 * para a biblioteca inteira era caro). O painel pede só o torrent selecionado,
 * uma vez por segundo, enquanto ele estiver na tela.
 */
function useTorrentDetails(infoHash: string | null): TorrentDetails | null {
  const [details, setDetails] = useState<TorrentDetails | null>(null);

  useEffect(() => {
    setDetails(null);
    if (!infoHash) return;

    let alive = true;
    const load = async () => {
      try {
        const next = await engineApi.details(infoHash);
        if (alive) setDetails(next);
      } catch {
        // O torrent pode ter saído da lista entre o snapshot e o pedido.
      }
    };

    void load();
    const timer = window.setInterval(load, 1000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [infoHash]);

  return details;
}

const tabDefs: { id: Tab; labelKey: 'tabGeneral' | 'tabFiles' | 'tabPeers' | 'tabTrackers' | 'tabSpeed'; icon: typeof Info }[] = [
  { id: 'overview', labelKey: 'tabGeneral', icon: Info },
  { id: 'files', labelKey: 'tabFiles', icon: HardDrive },
  { id: 'peers', labelKey: 'tabPeers', icon: Users },
  { id: 'trackers', labelKey: 'tabTrackers', icon: Radio },
  { id: 'speed', labelKey: 'tabSpeed', icon: Activity },
];

function Stat({ label, value, tone = 'text' }: { label: string; value: string; tone?: 'text' | 'accent' | 'green' | 'muted' }) {
  const color =
    tone === 'accent'
      ? 'text-accent'
      : tone === 'green'
        ? 'text-green'
        : tone === 'muted'
          ? 'text-[var(--text-faint)]'
          : 'text-fg-hi';
  return (
    <div className="flex items-baseline justify-between gap-4 py-[5px]">
      <span className="shrink-0 text-[11px] text-[var(--text-faint)]">{label}</span>
      <span className={'truncate text-right text-[11.5px] font-medium tabular-nums ' + color} data-tip={value}>
        {value}
      </span>
    </div>
  );
}

function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <p className="mb-1 mt-4 text-[10px] font-semibold uppercase tracking-[0.14em] text-[var(--text-faint)] first:mt-0">
      {children}
    </p>
  );
}

const PURPLE_FILL =
  'linear-gradient(90deg, rgb(var(--accent-strong-rgb)) 0%, rgb(var(--accent-rgb)) 55%, rgb(var(--accent-ink-rgb)) 100%)';

/**
 * Cores das faixas segmentadas. Cada faixa do mapa cobre um trecho contíguo
 * do torrent e recebe uma cor conforme o que o motor contou ali.
 * `top`/`flat` formam um brilho bem suave (claro em cima, cor base embaixo —
 * sem escurecer a base, que era o ar de app antigo); `soft` é o fantasma da
 * célula enquanto ela ainda não encheu; `flat` é a cor chapa da legenda.
 */
const SEGMENT = {
  downloaded: { top: 'var(--seg-down-top)', flat: 'var(--seg-down)', soft: 'var(--seg-down-soft)' },
  common: { top: 'var(--seg-common-top)', flat: 'var(--seg-common)', soft: 'var(--seg-common-soft)' },
  rare: { top: 'var(--seg-rare-top)', flat: 'var(--seg-rare)', soft: 'var(--seg-rare-soft)' },
  missing: { top: 'var(--seg-missing-top)', flat: 'var(--seg-missing)', soft: 'var(--seg-missing-soft)' },
  idle: { top: 'var(--seg-idle-top)', flat: 'var(--seg-idle)', soft: 'transparent' },
} as const;

type SegmentTone = keyof typeof SEGMENT;

/** trilho das três barras: um chão macio, sem bisel nem verniz */
const BAR_TRACK =
  'relative h-[9px] overflow-hidden rounded-full bg-hi/[0.05] ring-1 ring-inset ring-hi/[0.045] ' +
  'transition-[filter] duration-150 hover:brightness-[1.08]';
/** rótulo | barra | valor — as três linhas e a legenda compartilham a grade */
const BAR_GRID = 'grid grid-cols-[112px_minmax(0,1fr)_92px] items-center gap-x-3';
/** fronteira do que já está no disco: fio que nasce e morre em transparência */
const EDGE_FADE =
  'linear-gradient(180deg, transparent 0%, var(--edge-line) 38%, var(--edge-line) 62%, transparent 100%)';

/** Barra linear tradicional: a porcentagem geral do download. */
function ProgressBar({ value, shimmer }: { value: number; shimmer?: boolean }) {
  const pct = Math.max(0, Math.min(1, value)) * 100;
  return (
    <div className={BAR_TRACK}>
      {pct > 0 && (
        <div
          className={'h-full transition-[width] duration-500 ease-out' + (shimmer ? ' bar-shimmer' : '')}
          style={{
            width: pct + '%',
            background: PURPLE_FILL,
            boxShadow: '0 0 10px var(--accent-glow)',
          }}
        />
      )}
    </div>
  );
}

/**
 * Barra segmentada: uma célula por faixa do mapa de peças, coladas umas nas
 * outras, sem separador — faixas vizinhas do mesmo estado formam um bloco só,
 * e a barra lê como banda contínua. Só a mudança de estado aparece como corte.
 * - `fillAt`/`fillRatio` cortam a célula que está sendo baixada agora;
 * - `edge` desenha a fronteira do que já está no disco;
 * - `shade` (0..1) dá profundidade à barra de rede: quanto melhor a rede cobre
 *   a faixa, mais viva ela fica — a cor continua dizendo o estado;
 * - `live` faz a célula em andamento cintilar.
 */
function SegmentedBar({
  tones,
  shade,
  fillAt = -1,
  fillRatio = 1,
  edge = -1,
  live = false,
  label,
}: {
  tones: SegmentTone[];
  shade?: number[];
  fillAt?: number;
  fillRatio?: number;
  edge?: number;
  live?: boolean;
  label?: string;
}) {
  const total = tones.length;
  if (total === 0) {
    return <div className={BAR_TRACK} />;
  }
  return (
    <div className={BAR_TRACK} role="img" aria-label={label}>
      <div className="flex h-full">
        {tones.map((tone, index) => {
          const segment = SEGMENT[tone];
          const inflight = index === fillAt;
          const width = tone === 'idle' ? 0 : (inflight ? Math.max(0, Math.min(1, fillRatio)) : 1) * 100;
          const offer = shade?.[index];
          return (
            <span
              key={index}
              className="relative h-full min-w-px flex-1 overflow-hidden"
              style={{ background: segment.soft }}
            >
              {width > 0 && (
                <span
                  className={
                    'absolute inset-y-0 left-0 block transition-[width] duration-500 ease-out' +
                    (live && inflight ? ' bar-shimmer' : '')
                  }
                  style={{
                    width: width + '%',
                    background: `linear-gradient(180deg, ${segment.top} 0%, ${segment.flat} 100%)`,
                    // o que está no disco tem opacidade cheia; o que vem da rede
                    // respira conforme a cobertura — vale para as duas barras
                    opacity: offer == null || tone === 'downloaded' ? 1 : 0.62 + 0.38 * offer,
                  }}
                />
              )}
            </span>
          );
        })}
      </div>
      {edge >= 0 && (
        <span
          className="pointer-events-none absolute inset-y-0 w-px"
          style={{ left: `calc(${((edge + 1) / total) * 100}% - 0.5px)`, background: EDGE_FADE, boxShadow: '0 0 6px var(--edge-glow)' }}
        />
      )}
    </div>
  );
}

function BarRow({
  label,
  display,
  tip,
  children,
}: {
  label: string;
  display: string;
  tip: string;
  children: React.ReactNode;
}) {
  return (
    <div className={BAR_GRID}>
      <span className="truncate text-[11px] leading-none text-[var(--text-faint)]" data-tip={tip}>
        {label}
      </span>
      <div className="min-w-0">{children}</div>
      <span className="truncate text-right text-[10.5px] tabular-nums leading-none text-[var(--text-muted)]" data-tip={tip}>
        {display}
      </span>
    </div>
  );
}

/**
 * Faixa -> cor. A ordem de prioridade é a mesma da legenda: o que está no
 * disco manda (roxo); numa faixa ainda intocada, o que a rede oferece decide
 * entre comum (verde), raro (azul) e indisponível (vermelho).
 */
function distributionTones(map: PieceMap): SegmentTone[] {
  return map.pieces.map((count, index) => {
    if (count === 0) return 'idle';
    const have = map.have[index] ?? 0;
    const bucket = map.downloadedBucket[index] ?? 0;
    // roxo quando a faixa começou a baixar, mesmo que só parte das peças
    if (have > 0 || bucket > 0) return 'downloaded';
    return availabilityTone(map, index);
  });
}

/** Legenda das barras segmentadas: só os estados que existem de fato. */
function PieceLegend({ tones }: { tones: SegmentTone[] }) {
  const t = useT();
  const names: Record<SegmentTone, string> = {
    downloaded: t.legendDownloaded,
    common: t.legendCommon,
    rare: t.legendRare,
    missing: t.legendUnavailable,
    idle: t.legendNotDownloaded,
  };
  const order: SegmentTone[] = ['downloaded', 'common', 'rare', 'missing', 'idle'];
  const present = new Set(tones);
  const items = order.filter((tone) => present.has(tone));
  if (items.length === 0) return null;
  return (
    <div className={BAR_GRID}>
      <span />
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        {items.map((tone) => (
          <span key={tone} className="flex items-center gap-1.5 text-[10px] leading-none text-[var(--text-faint)]">
            <span
              className="h-1.5 w-1.5 shrink-0 rounded-full ring-1 ring-inset ring-hi/15"
              style={{ background: SEGMENT[tone].flat }}
            />
            {names[tone]}
          </span>
        ))}
      </div>
      <span />
    </div>
  );
}

/**
 * Faixa -> cor da barra de rede. O que já está no disco não aparece aqui (é a
 * barra de distribuição que mostra isso): para uma faixa baixada contamos as
 * outras fontes; para uma faixa vazia contamos as peças que alguém oferece.
 * Metade ou menos = rara; ninguém oferece = indisponível.
 */
function availabilityTone(map: PieceMap, index: number): SegmentTone {
  const count = map.pieces[index] ?? 0;
  if (count === 0) return 'idle';
  const have = map.have[index] ?? 0;
  const sources = map.sources[index] ?? 0;
  if (have === 0) {
    // barra de rede: nada da faixa está no disco, então só a rede conta
    if (sources === 0) return 'missing';
    return sources * 2 <= count ? 'rare' : 'common';
  }
  const common = map.common[index] ?? 0;
  if (common === 0) return 'rare';
  return common * 2 <= have ? 'rare' : 'common';
}

function Overview({ torrent, details, t, locale }: { torrent: Torrent; details: TorrentDetails | null; t: ReturnType<typeof useT>; locale: ReturnType<typeof useLocale> }) {
  const [copied, setCopied] = useState(false);
  const [tagInput, setTagInput] = useState('');
  const setTags = useAppStore((s) => s.setTags);
  const moveTorrent = useAppStore((s) => s.moveTorrent);
  const exportTorrent = useAppStore((s) => s.exportTorrent);
  const hasMeta = torrent.size > 0 || (details?.files.length ?? 0) > 0;
  const remaining = Math.max(0, torrent.size - torrent.downloaded);

  // Barras de peças: o motor conta, peça a peça, o que já temos e o que cada
  // peer conectado anunciou; aqui só reduzimos essas contagens a faixas.
  const pieceMap = details?.pieceMap ?? EMPTY_PIECE_MAP;
  const { pieces, have, sources } = pieceMap;
  const pieceTotal = pieces.reduce((sum, count) => sum + count, 0);
  const distribution = hasMeta && pieceTotal > 0 ? distributionTones(pieceMap) : [];
  const availability = hasMeta && pieceTotal > 0 ? pieces.map((_, index) => availabilityTone(pieceMap, index)) : [];
  const piecesHave = have.reduce((sum, count) => sum + count, 0);
  const piecesWithSource = sources.reduce((sum, count) => sum + count, 0);
  const connectedPeers = torrent.peers.connected + torrent.seeds.connected;
  const downloading = torrent.status === 'downloading';
  // faixa onde a descarga está acontecendo agora: a última com peças baixadas
  const inflight = (() => {
    for (let index = distribution.length - 1; index >= 0; index -= 1) {
      if (distribution[index] === 'downloaded') return index;
    }
    return -1;
  })();
  // quanto daquela faixa já chegou, para a barra não arredondar a ponta
  const inflightRatio =
    inflight >= 0
      ? Math.max(0, Math.min(1, (pieceMap.downloadedBucket[inflight] ?? 0) / Math.max(1, (pieces[inflight] ?? 0) * 5)))
      : 1;
  const inflightPartial = inflight >= 0 && inflightRatio < 1 ? inflight : -1;
  // profundidade da barra de rede: cobertura da rede naquela faixa (0..1).
  // onde já temos peças, é quanto do que temos outros peers também têm;
  // onde ainda não temos nada, é quanto da faixa a rede consegue oferecer.
  const availabilityShade = pieces.map((count, index) => {
    if (count === 0) return 1;
    const haveCount = have[index] ?? 0;
    if (haveCount === 0) return Math.max(0, Math.min(1, (sources[index] ?? 0) / count));
    return Math.max(0, Math.min(1, (pieceMap.common[index] ?? 0) / haveCount));
  });
  const availabilityDisplay =
    !hasMeta || pieceTotal === 0
      ? '—'
      : connectedPeers === 0
        ? t.noPeers
        : t.piecesAvailable(t.pieceCount(piecesWithSource), t.pieceCount(pieceTotal));

  const addTag = () => {
    const tag = tagInput.trim();
    if (!tag) return;
    setTagInput('');
    if (torrent.tags.includes(tag)) return;
    void setTags(torrent.infoHash, [...torrent.tags, tag]);
  };

  const copy = () => {
    void navigator.clipboard?.writeText(torrent.magnet);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };

  return (
    <div>
      {torrent.error && (
        <div className="mb-2 rounded-lg border border-coral/25 bg-coral/10 px-3 py-2 text-[11.5px] text-coral">
          {torrent.error}
        </div>
      )}

      <div className="mb-4 space-y-2.5 rounded-field border border-line bg-panel-2/40 px-3 py-3">
        <BarRow
          label={t.downloadProgress}
          display={hasMeta ? formatPercent(torrent.progress, 1) : t.waiting}
          tip={t.downloadProgressTip}
        >
          <ProgressBar value={torrent.progress} shimmer={downloading} />
        </BarRow>
        <BarRow
          label={t.pieceDistribution}
          display={pieceTotal > 0 ? t.pieceRatio(piecesHave, pieceTotal) : '—'}
          tip={t.pieceDistributionTip}
        >
          <SegmentedBar
            tones={distribution}
            label={t.pieceDistributionTip}
            shade={availabilityShade}
            fillAt={inflightPartial}
            fillRatio={inflightRatio}
            edge={downloading && inflight >= 0 ? inflight : -1}
            live={downloading}
          />
        </BarRow>
        <BarRow
          label={t.networkAvailability}
          display={availabilityDisplay}
          tip={t.networkAvailabilityTip}
        >
          <SegmentedBar tones={availability} shade={availabilityShade} label={t.networkAvailabilityTip} />
        </BarRow>
        {availability.length > 0 && <PieceLegend tones={[...distribution, ...availability]} />}
      </div>

      <SectionTitle>{t.transferSection}</SectionTitle>
      <div className="grid grid-cols-2 gap-x-10">
        <div>
          <Stat label={t.remaining} value={hasMeta ? formatBytes(remaining) : '—'} />
          <Stat
            label={t.downloadSpeed}
            value={torrent.downloadRate > 0 ? formatSpeed(torrent.downloadRate) : '0 B/s'}
            tone={torrent.downloadRate > 0 ? 'accent' : 'muted'}
          />
          <Stat
            label={t.uploadSpeed}
            value={torrent.uploadRate > 0 ? formatSpeed(torrent.uploadRate) : '0 B/s'}
            tone={torrent.uploadRate > 0 ? 'green' : 'muted'}
          />
          <Stat label={t.downloadedUploaded} value={formatBytes(torrent.downloaded) + ' / ' + formatBytes(torrent.uploaded)} />
        </div>
        <div>
          <Stat label={t.shareRatio} value={torrent.ratio.toFixed(3)} />
          <Stat label={t.connectedSeeds} value={String(torrent.seeds.connected)} />
          <Stat
            label={t.connectedPeers}
            value={
              torrent.peers.total !== null
                ? torrent.peers.connected + ' / ' + torrent.peers.total
                : String(torrent.peers.connected)
            }
          />
          <Stat label={t.eta} value={torrent.status === 'seeding' ? '—' : formatEta(torrent.etaSeconds, locale)} />
          <Stat
            label={t.averagePieceTime}
            value={
              torrent.averagePieceMs === null
                ? '—'
                : torrent.averagePieceMs < 1000
                  ? torrent.averagePieceMs + ' ms'
                  : (torrent.averagePieceMs / 1000).toFixed(1) + ' s'
            }
          />
          {torrent.checkedBytes !== null && torrent.checkedBytes > 0 && (
            <Stat label={t.verifiedOnDisk} value={formatBytes(torrent.checkedBytes)} />
          )}
          <Stat
            label={t.seedingTime}
            value={torrent.completedAt === null ? '—' : formatEta(Math.round(torrent.seedingSeconds), locale)}
          />
          <Stat
            label={t.seedingRules}
            value={
              torrent.seedRatioLimit === 0 && torrent.seedTimeLimitMinutes === 0
                ? t.seedRuleFollowGlobal
                : [
                    torrent.seedRatioLimit > 0 ? t.seedRatioLabel(torrent.seedRatioLimit) : null,
                    torrent.seedTimeLimitMinutes > 0 ? t.seedTimeValue(torrent.seedTimeLimitMinutes) : null,
                  ]
                    .filter(Boolean)
                    .join(' · ')
            }
            tone={torrent.seedingDone ? 'muted' : 'text'}
          />
        </div>
      </div>

      <SectionTitle>{t.actionsSection}</SectionTitle>
      <div className="flex flex-wrap items-center gap-1.5">
        <button
          className="btn-ghost !px-2 !py-1 text-[11px]"
          data-tip={t.moveDataHint}
          disabled={torrent.status === 'checking'}
          onClick={() => void moveTorrent(torrent.infoHash)}
        >
          <FolderInput size={12} />
          {t.moveData}
        </button>
        <button
          className="btn-ghost !px-2 !py-1 text-[11px]"
          onClick={() => void exportTorrent(torrent.infoHash)}
        >
          <Download size={12} />
          {t.exportTorrent}
        </button>
      </div>

      <SectionTitle>{t.seedRuleTitle}</SectionTitle>
      <SeedingRules torrent={torrent} />

      <SectionTitle>{t.generalSection}</SectionTitle>
      <div className="grid grid-cols-2 gap-x-10">
        <div>
          <Stat label={t.progress} value={hasMeta ? formatPercent(torrent.progress, 1) : t.waitingMetadata} />
          <Stat label={t.status} value={statusTone(torrent.status, t).label} />
          <Stat label={t.savedAt} value={torrent.savePath || '—'} />
          <Stat label={t.added} value={formatDate(torrent.addedAt, locale)} />
        </div>
        <div>
          <Stat label={t.completed} value={formatDate(torrent.completedAt, locale)} />
          <Stat label={t.infoHash} value={torrent.infoHash || '—'} tone="muted" />
          <div className="flex items-center gap-1 py-[5px]">
            <button className="btn-ghost !px-2 !py-1 text-[11px]" onClick={copy} data-tip={t.copyMagnet}>
              {copied ? <Check size={12} className="text-green" /> : <Copy size={12} />}
              {copied ? t.copied : t.copyMagnet}
            </button>
            <button
              className="btn-ghost !px-2 !py-1 text-[11px]"
              onClick={() => void navigator.clipboard?.writeText(torrent.infoHash)}
              data-tip={t.copyInfoHash}
            >
              <Copy size={12} />
              Info hash
            </button>
          </div>
        </div>
      </div>

      <SectionTitle>{t.tagsSection}</SectionTitle>
      <div className="flex flex-wrap items-center gap-1.5">
        {torrent.tags.map((tag) => (
          <span key={tag} className="chip">
            <span className="h-1 w-1 rounded-full bg-accent" />
            {tag}
            <button
              className="ml-1 text-[var(--text-faint)] transition-colors hover:text-coral"
              data-tip={t.removeTag}
              aria-label={t.removeTag}
              onClick={() => void setTags(torrent.infoHash, torrent.tags.filter((item) => item !== tag))}
            >
              <X size={9} />
            </button>
          </span>
        ))}
        <input
          value={tagInput}
          onChange={(event) => setTagInput(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault();
              addTag();
            }
          }}
          placeholder={t.addTagPlaceholder}
          className="input h-6 w-36 !px-2 text-[10.5px]"
          spellCheck={false}
        />
      </div>
      <p className="mt-1 text-[10px] text-[var(--text-faint)]">{t.tagSavedHint}</p>
    </div>
  );
}

/**
 * Regras de semeadura do torrent: campos com o valor efetivo (próprio ou
 * herdado) e um botão que grava a escolha. Zero nos dois campos volta a valer
 * a regra global.
 */
function SeedingRules({ torrent }: { torrent: Torrent }) {
  const t = useT();
  const setSeedingRules = useAppStore((s) => s.setSeedingRules);
  const own = torrent.seedRatioLimit > 0 || torrent.seedTimeLimitMinutes > 0;
  const [ratio, setRatio] = useState(String(torrent.seedRatioLimit));
  const [minutes, setMinutes] = useState(String(torrent.seedTimeLimitMinutes));

  // Outro torrent (ou uma regra recém-gravada) recarrega os campos.
  useEffect(() => {
    setRatio(String(torrent.seedRatioLimit));
    setMinutes(String(torrent.seedTimeLimitMinutes));
  }, [torrent.infoHash, torrent.seedRatioLimit, torrent.seedTimeLimitMinutes]);

  const commit = () => {
    const nextRatio = clampRatio(Number(ratio) || 0);
    const nextMinutes = Math.max(0, Math.min(525600, Math.round(Number(minutes) || 0)));
    if (nextRatio === torrent.seedRatioLimit && nextMinutes === torrent.seedTimeLimitMinutes) return;
    void setSeedingRules(torrent.infoHash, nextRatio, nextMinutes);
  };

  return (
    <div className="rounded-field border border-line bg-panel-2/40 px-3 py-2.5">
      <div className="grid grid-cols-2 gap-3">
        <label className="flex items-center justify-between gap-2 text-[11px] text-[var(--text-muted)]">
          <span className="truncate">{t.seedRatioLimit}</span>
          <input
            type="number"
            min={0}
            max={100}
            step={0.1}
            value={ratio}
            onChange={(e) => setRatio(e.target.value)}
            className="input h-6 w-16 text-right text-[11px] tabular-nums"
            placeholder={t.seedRuleRatioPlaceholder}
          />
        </label>
        <label className="flex items-center justify-between gap-2 text-[11px] text-[var(--text-muted)]">
          <span className="truncate">{t.seedTimeLimit}</span>
          <input
            type="number"
            min={0}
            max={525600}
            value={minutes}
            onChange={(e) => setMinutes(e.target.value)}
            className="input h-6 w-16 text-right text-[11px] tabular-nums"
            placeholder={t.seedRuleMinutesPlaceholder}
          />
        </label>
      </div>
      <div className="mt-2 flex items-center gap-2">
        <span className="flex-1 truncate text-[10px] text-[var(--text-faint)]">
          {own ? t.seedRuleOwn : t.seedRuleFollowGlobal}
        </span>
        <button className="btn-ghost !px-2 !py-1 text-[10.5px]" onClick={commit}>
          {t.apply}
        </button>
      </div>
    </div>
  );
}

function EmptyList({ text }: { text: string }) {
  return <div className="px-3 py-8 text-center text-[12px] text-[var(--text-faint)]">{text}</div>;
}

function Files({ torrent, details, t }: { torrent: Torrent; details: TorrentDetails | null; t: ReturnType<typeof useT> }) {
  const setFilesWanted = useAppStore((s) => s.setFilesWanted);
  const setError = useAppStore((s) => s.setError);

  if (!details) {
    return <EmptyList text={t.loadingFiles} />;
  }

  const files = details.files;
  if (files.length === 0) {
    return <EmptyList text={t.filesAppearHint} />;
  }

  const toggle = (file: TorrentFile) => {
    const wanted = files.filter((item) => item.wanted).map((item) => item.index);
    const next = file.wanted
      ? wanted.filter((index) => index !== file.index)
      : [...wanted, file.index].sort((a, b) => a - b);
    if (next.length === 0) {
      setError(t.keepOneFileSelected);
      return;
    }
    void setFilesWanted(torrent.infoHash, next);
  };

  const disabled = torrent.status === 'checking' || torrent.status === 'error';

  return (
    <div className="overflow-hidden rounded-field border border-line">
      <div className="grid grid-cols-[24px_minmax(0,1fr)_90px_120px] gap-3 border-b border-line bg-panel-2/60 px-3 py-1.5 text-[10px] font-semibold uppercase tracking-[0.12em] text-[var(--text-faint)]">
        <span />
        <span>{t.fileCol}</span>
        <span className="text-right">{t.sizeCol}</span>
        <span>{t.progressCol}</span>
      </div>
      <div className="max-h-[260px] overflow-auto">
        {files.map((file) => {
          const progress = file.size > 0 ? Math.min(1, file.downloaded / file.size) : 0;
          return (
            <div
              key={file.index}
              className="grid grid-cols-[24px_minmax(0,1fr)_90px_120px] items-center gap-3 border-b border-edge px-3 py-2 last:border-b-0"
            >
              <button
                className="flex h-5 w-5 items-center justify-center rounded text-[var(--text-faint)] hover:text-paper disabled:opacity-40"
                onClick={() => toggle(file)}
                disabled={disabled}
                data-tip={file.wanted ? t.dontDownloadFile : t.downloadFile}
              >
                {file.wanted ? <CheckSquare size={14} className="text-accent" /> : <Square size={14} />}
              </button>
              <div className="min-w-0">
                <p className={'truncate text-[11.5px] ' + (file.wanted ? 'text-fg-hi' : 'text-[var(--text-faint)] line-through')}>
                  {file.name}
                </p>
                <p className="truncate text-[10px] text-[var(--text-faint)]">{file.path}</p>
              </div>
              <span className="text-right text-[11px] tabular-nums text-[var(--text-muted)]">{formatBytes(file.size)}</span>
              <div className="flex items-center gap-2">
                <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-well">
                  <div
                    className={'h-full rounded-full ' + (progress >= 1 ? 'bg-green' : 'bg-accent')}
                    style={{ width: progress * 100 + '%' }}
                  />
                </div>
                <span className="w-9 text-right text-[10px] tabular-nums text-[var(--text-faint)]">
                  {formatPercent(progress, 0)}
                </span>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

function Peers({ torrent, t }: { torrent: Torrent; t: ReturnType<typeof useT> }) {
  const peers = torrent.peers;
  const known = peers.total !== null;
  const rows = [
    { label: t.peersConnected, value: peers.connected },
    { label: t.connectedSeeds, value: torrent.seeds.connected },
    { label: t.known, value: known ? peers.total : null },
  ];

  // Só mostramos o que o motor realmente conta; zeros ficam visíveis.
  const protocol = [
    { label: 'TCP', value: peers.tcp },
    { label: 'uTP', value: peers.utp },
    { label: 'SOCKS', value: peers.socks },
  ].filter((item) => item.value > 0);

  return (
    <div>
      <div className="grid max-w-xl grid-cols-3 gap-2">
        {rows.map((item) => (
          <div key={item.label} className="rounded-field border border-line bg-panel-2/50 px-3 py-2.5">
            <p className="text-[10px] uppercase tracking-wide text-[var(--text-faint)]">{item.label}</p>
            <p className="mt-1 text-[17px] font-semibold tabular-nums text-fg-hi">
              {item.value === null ? '—' : item.value}
            </p>
          </div>
        ))}
      </div>

      {(peers.connecting > 0 || peers.queued > 0) && (
        <p className="mt-3 text-[11px] text-[var(--text-muted)]">
          {peers.connecting > 0 && <>{t.connectingTo(peers.connecting)}</>}
          {peers.connecting > 0 && peers.queued > 0 && ' '}
          {peers.queued > 0 && <>{t.inConnectionQueue(peers.queued)}</>}
        </p>
      )}

      {protocol.length > 0 && (
        <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-[var(--text-muted)]">
          {protocol.map((item) => (
            <span key={item.label} className="tabular-nums">
              <span className="text-[var(--text-faint)]">{item.label}</span> {item.value}
            </span>
          ))}
        </div>
      )}

      <p className="mt-3 max-w-xl text-[11px] leading-relaxed text-[var(--text-faint)]">
        {t.peersAggregateHint}
      </p>
    </div>
  );
}

function Trackers({ details, t }: { details: TorrentDetails | null; t: ReturnType<typeof useT> }) {
  if (!details) {
    return <EmptyList text={t.loadingTrackers} />;
  }
  if (details.trackers.length === 0) {
    return (
      <EmptyList text={t.noTrackersHint} />
    );
  }
  return (
    <div>
      <div className="overflow-hidden rounded-field border border-line">
        <div className="border-b border-line bg-panel-2/60 px-3 py-1.5 text-[10px] font-semibold uppercase tracking-[0.12em] text-[var(--text-faint)]">
          Tracker
        </div>
        <div className="max-h-[220px] overflow-auto">
          {details.trackers.map((tracker) => (
            <div key={tracker.url} className="border-b border-edge px-3 py-2 last:border-b-0">
              <span className="block truncate font-mono text-[11px] text-[var(--text-muted)]" data-tip={tracker.url}>
                {tracker.url}
              </span>
            </div>
          ))}
        </div>
      </div>
      <p className="mt-2 text-[11px] leading-relaxed text-[var(--text-faint)]">
        {t.trackerAnnounceHint}
      </p>
    </div>
  );
}

function DetailsPanelComponent({
  height,
  progress,
  onToggle,
}: {
  height: number;
  progress: number;
  onToggle: () => void;
}) {
  const t = useT();
  const locale = useLocale();
  const selected = useAppStore((s) => s.getSelectedTorrent());
  const details = useTorrentDetails(selected?.infoHash ?? null);
  const [tab, setTab] = useState<Tab>('overview');

  // morphing contínuo: ao arrastar além do mínimo, o painel encolhe e a tira minimizada surge
  const p = progress;

  return (
    <div data-keeps-selection className="panel relative flex shrink-0 flex-col overflow-hidden" style={{ height }}>
      {/* camada completa */}
      <div
        className="flex min-h-0 flex-1 flex-col"
        style={{ opacity: 1 - p, pointerEvents: p < 0.5 ? 'auto' : 'none' }}
      >
        <div className="flex items-center border-b border-line px-2">
          {tabDefs.map((td) => {
            const Icon = td.icon;
            const active = tab === td.id;
            const count =
              !selected || td.id === 'overview' || td.id === 'speed'
                ? null
                : td.id === 'files'
                  ? (details?.files.length ?? 0)
                  : td.id === 'peers'
                    ? selected.peers.connected
                    : (details?.trackers.length ?? 0);
            return (
              <button
                key={td.id}
                onClick={() => setTab(td.id)}
                className={
                  'relative flex items-center gap-1.5 px-3 py-2.5 text-[11.5px] font-medium transition-colors ' +
                  (active ? 'text-paper' : 'text-[var(--text-faint)] hover:text-[var(--text-muted)]')
                }
              >
                <Icon size={12} />
                <span>{t[td.labelKey]}</span>
                {count !== null && count > 0 ? (
                  <span className="rounded bg-panel-3 px-1 text-[9.5px] tabular-nums text-[var(--text-muted)]">{count}</span>
                ) : null}
                {active ? <span className="absolute inset-x-2 bottom-0 h-[2px] rounded-full bg-accent" /> : null}
              </button>
            );
          })}
          <div className="flex-1" />
          <span className="max-w-[280px] truncate pr-1 text-[11.5px] text-[var(--text-faint)]">
            {selected ? selected.name : t.noTorrentSelected}
          </span>
          <button
            className="btn-icon !h-6 !w-6 shrink-0"
            data-tip={t.collapseDetails}
            aria-label={t.collapseDetails}
            onClick={onToggle}
          >
            <X size={13} />
          </button>
        </div>

        {/* aba de velocidade: sem rolagem — o gráfico preenche a altura que o
            painel tiver (é redimensionável), então ele nunca fica cortado */}
        <div
          className={
            'flex min-h-0 flex-1 flex-col p-4 ' +
            (tab === 'speed' && selected ? 'overflow-hidden' : 'overflow-auto')
          }
        >
          {!selected ? (
            <EmptyList text={t.selectTorrentHint} />
          ) : tab === 'overview' ? (
            <Overview torrent={selected} details={details} t={t} locale={locale} />
          ) : tab === 'files' ? (
            <Files torrent={selected} details={details} t={t} />
          ) : tab === 'peers' ? (
            <Peers torrent={selected} t={t} />
          ) : tab === 'trackers' ? (
            <Trackers details={details} t={t} />
          ) : (
            <SpeedGraph torrent={selected} />
          )}
        </div>
      </div>

      {/* tira minimizada (sobreposta ao topo): identificação+métrica rápida · rede · saúde+expandir */}
      <div
        className="absolute inset-x-0 top-0 flex items-center gap-3 border-b border-line/60 px-3"
        style={{ height: 38, opacity: p, pointerEvents: p >= 0.5 ? 'auto' : 'none' }}
      >
        {selected ? (
          <>
            {/* esquerda: nome + progresso rápido */}
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <Activity size={12} className="shrink-0 text-accent" />
              <span className="min-w-0 truncate text-[11.5px] font-medium text-[var(--text-muted)]">
                {selected.name}
              </span>
              <span className="h-[3px] w-14 shrink-0 overflow-hidden rounded-full bg-well">
                <span
                  className={'block h-full rounded-full' + (selected.status === 'downloading' ? ' bar-shimmer' : '')}
                  style={{
                    width: `${Math.min(selected.progress * 100, 100)}%`,
                    background: 'linear-gradient(90deg, rgb(var(--accent-strong-rgb)), rgb(var(--accent-rgb)))',
                  }}
                />
              </span>
              <span className="shrink-0 text-[10.5px] tabular-nums text-[var(--text-faint)]">
                {formatPercent(selected.progress)}
              </span>
            </div>

            {/* centro: métricas de rede */}
            <div className="flex shrink-0 items-center gap-3 text-[11px] tabular-nums text-[var(--text-muted)]">
              <span className="flex items-center gap-1">
                <ArrowDown size={11} className="text-accent" />
                {selected.downloadRate > 0 ? formatSpeed(selected.downloadRate) : '—'}
              </span>
              <span className="flex items-center gap-1">
                <ArrowUp size={11} className="text-green" />
                {selected.uploadRate > 0 ? formatSpeed(selected.uploadRate) : '—'}
              </span>
              {selected.status === 'downloading' && selected.etaSeconds !== null && (
                <span className="text-[var(--text-faint)]">ETA {formatEta(selected.etaSeconds)}</span>
              )}
            </div>

            {/* direita: saúde da rede + expandir */}
            <div className="flex shrink-0 items-center gap-3">
              <span className="text-[11px] tabular-nums text-[var(--text-faint)]">
                {t.colSeeds}:{' '}
                <span className="text-green">{selected.seeds.connected}</span>
                {selected.seeds.total !== null ? `/${selected.seeds.total}` : ''}
              </span>
              <button
                className="btn-icon !h-6 !w-6 shrink-0"
                data-tip={t.expandDetails}
                aria-label={t.expandDetails}
                onClick={onToggle}
              >
                <ChevronUp size={13} />
              </button>
            </div>
          </>
        ) : (
          <>
            <Activity size={12} className="shrink-0 text-accent" />
            <span className="shrink-0 text-[11.5px] font-medium text-[var(--text-muted)]">{t.details}</span>
            <span className="min-w-0 flex-1 truncate text-[11px] text-[var(--text-faint)]">
              {t.noTorrentSelected}
            </span>
            <button
              className="btn-icon !h-6 !w-6 shrink-0"
              data-tip={t.expandDetails}
              aria-label={t.expandDetails}
              onClick={onToggle}
            >
              <ChevronUp size={13} />
            </button>
          </>
        )}
      </div>
    </div>
  );
}

export const DetailsPanel = memo(DetailsPanelComponent);