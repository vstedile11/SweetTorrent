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

const EMPTY_PIECE_MAP: PieceMap = { totalPieces: 0, pieces: [], have: [], availability: [] };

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
          : 'text-[#dfe4ea]';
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

const PURPLE_FILL = 'linear-gradient(90deg, #7c3aed 0%, #a78bfa 55%, #c4b5fd 100%)';

/* fundo da barra de disponibilidade quando não há dados: mesma família escura */
const AVAIL_FILL = 'linear-gradient(90deg, #171f45 0%, #2f2a63 60%, #5e35b1 100%)';

/**
 * Barra cheia do jeito antigo, com marcas finas por cima onde há peça baixada
 * fora da parte contínua (o download não vem sempre em ordem).
 * `pieces` é a fração pronta de cada trecho do torrent (0..1).
 */
function ProgressBar({
  value,
  fill,
  glow,
  pieces,
  shimmer,
}: {
  value: number;
  fill: string;
  glow: string;
  pieces?: number[];
  shimmer?: boolean;
}) {
  const pct = Math.max(0, Math.min(1, value)) * 100;
  const total = pieces?.length ?? 0;
  return (
    <div className="relative h-[10px] overflow-hidden rounded-full bg-[#0b0d12] ring-1 ring-inset ring-white/[0.04]">
      {pct > 0 && (
        <div
          className={'h-full rounded-full transition-[width] duration-500 ease-out' + (shimmer ? ' bar-shimmer' : '')}
          style={{
            width: pct + '%',
            background: fill,
            boxShadow: `inset 0 1px 0 rgba(255,255,255,0.18), 0 0 10px ${glow}`,
          }}
        />
      )}
      {total > 0 && (
        <div className="pointer-events-none absolute inset-0">
          {pieces!.map((fraction, index) => {
            if (fraction <= 0) return null;
            // marca só o que já temos adiante da parte contínua da barra
            const center = (index + 0.5) / total;
            if (center <= value + 0.004) return null;
            return (
              <span
                key={index}
                className="absolute top-1/2 h-[6px] w-px -translate-x-1/2 -translate-y-1/2 rounded-full"
                style={{
                  left: center * 100 + '%',
                  background: 'rgba(216,196,255,0.85)',
                  opacity: 0.28 + 0.5 * Math.min(1, fraction),
                }}
              />
            );
          })}
        </div>
      )}
    </div>
  );
}

function BarRow({
  label,
  value,
  fill,
  glow,
  display,
  pieces,
  shimmer,
  tip,
}: {
  label: string;
  value: number;
  fill: string;
  glow: string;
  display: string;
  pieces?: number[];
  shimmer?: boolean;
  tip: string;
}) {
  return (
    <div className="flex items-center gap-3">
      <span className="w-[88px] shrink-0 text-[11px] text-[var(--text-faint)]">{label}</span>
      <div className="min-w-0 flex-1">
        <ProgressBar value={value} fill={fill} glow={glow} pieces={pieces} shimmer={shimmer} />
      </div>
      <span
        className="w-[84px] shrink-0 text-right text-[11px] tabular-nums text-[var(--text-muted)]"
        data-tip={tip}
      >
        {display}
      </span>
    </div>
  );
}

/**
 * Barra de disponibilidade: azul-escuro suave de fundo, roxo forte onde mais
 * peers conectados têm aquelas peças — nunca chega perto de branco.
 */
function availabilityGradient(availability: number[]): string {
  const total = availability.length;
  if (total === 0) return AVAIL_FILL;
  // média de 3 trechos: variações de um trecho só não viram listras na barra
  const smooth = availability.map((_, index) => {
    const from = Math.max(0, index - 1);
    const to = Math.min(total - 1, index + 1);
    let sum = 0;
    for (let i = from; i <= to; i += 1) sum += availability[i];
    return sum / (to - from + 1);
  });
  const best = Math.max(...smooth);
  if (best <= 0) return AVAIL_FILL;
  const stops = smooth.map((value, index) => {
    const weight = Math.min(1, value / best) ** 0.8;
    // rgb(23,31,69) azul-escuro → rgb(94,53,177) roxo saturado mas contido
    const red = Math.round(23 + (94 - 23) * weight);
    const green = Math.round(31 + (53 - 31) * weight);
    const blue = Math.round(69 + (177 - 69) * weight);
    const at = (((index + 0.5) / total) * 100).toFixed(2);
    return `rgb(${red},${green},${blue}) ${at}%`;
  });
  return `linear-gradient(90deg, ${stops.join(',')})`;
}

function Overview({ torrent, details, t, locale }: { torrent: Torrent; details: TorrentDetails | null; t: ReturnType<typeof useT>; locale: ReturnType<typeof useLocale> }) {
  const [copied, setCopied] = useState(false);
  const [tagInput, setTagInput] = useState('');
  const setTags = useAppStore((s) => s.setTags);
  const moveTorrent = useAppStore((s) => s.moveTorrent);
  const exportTorrent = useAppStore((s) => s.exportTorrent);
  const hasMeta = torrent.size > 0 || (details?.files.length ?? 0) > 0;
  const remaining = Math.max(0, torrent.size - torrent.downloaded);

  // Barras de peças: o motor manda quantas peças há em cada coluna, quantas já
  // temos e quantos peers conectados anunciaram cada uma.
  const { pieces, have, availability } = details?.pieceMap ?? EMPTY_PIECE_MAP;
  const haveFractions = pieces.map((count, index) => (count > 0 ? (have[index] ?? 0) / count : 0));
  const pieceTotal = pieces.reduce((sum, count) => sum + count, 0);
  const bestAvailability = availability.length > 0 ? Math.max(...availability) : 0;
  const averageSources =
    pieceTotal > 0
      ? availability.reduce((sum, value, index) => sum + value * (pieces[index] ?? 0), 0) / pieceTotal
      : 0;
  const connectedPeers = torrent.peers.connected + torrent.seeds.connected;
  const availabilityDisplay =
    !hasMeta || pieceTotal === 0
      ? '—'
      : connectedPeers === 0
        ? 'sem peers'
        : t.sources(averageSources.toFixed(1).replace('.', ','));
  const availabilityFill =
    hasMeta && pieceTotal > 0 && connectedPeers > 0 && bestAvailability > 0
      ? availabilityGradient(availability)
      : '';
  const availabilityBar = availabilityFill ? 1 : 0;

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

      <div className="mb-4 space-y-2">
        <BarRow
          label={t.downloaded}
          value={torrent.progress}
          fill={PURPLE_FILL}
          glow="rgba(167,139,250,0.30)"
          display={hasMeta ? formatPercent(torrent.progress, 1) : t.waiting}
          pieces={hasMeta ? haveFractions : undefined}
          shimmer={torrent.status === 'downloading'}
          tip={t.piecesAheadTip}
        />
        <BarRow
          label={t.availability}
          value={availabilityBar}
          fill={availabilityFill || AVAIL_FILL}
          glow="rgba(167,139,250,0.30)"
          display={availabilityDisplay}
          tip={t.availabilityTip}
        />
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
              className="grid grid-cols-[24px_minmax(0,1fr)_90px_120px] items-center gap-3 border-b border-[#1c2026] px-3 py-2 last:border-b-0"
            >
              <button
                className="flex h-5 w-5 items-center justify-center rounded text-[var(--text-faint)] hover:text-white disabled:opacity-40"
                onClick={() => toggle(file)}
                disabled={disabled}
                data-tip={file.wanted ? t.dontDownloadFile : t.downloadFile}
              >
                {file.wanted ? <CheckSquare size={14} className="text-accent" /> : <Square size={14} />}
              </button>
              <div className="min-w-0">
                <p className={'truncate text-[11.5px] ' + (file.wanted ? 'text-[#dfe4ea]' : 'text-[var(--text-faint)] line-through')}>
                  {file.name}
                </p>
                <p className="truncate text-[10px] text-[var(--text-faint)]">{file.path}</p>
              </div>
              <span className="text-right text-[11px] tabular-nums text-[var(--text-muted)]">{formatBytes(file.size)}</span>
              <div className="flex items-center gap-2">
                <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-[#0b0d12]">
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
            <p className="mt-1 text-[17px] font-semibold tabular-nums text-[#dfe4ea]">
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
            <div key={tracker.url} className="border-b border-[#1c2026] px-3 py-2 last:border-b-0">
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
                  (active ? 'text-white' : 'text-[var(--text-faint)] hover:text-[var(--text-muted)]')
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
              <span className="h-[3px] w-14 shrink-0 overflow-hidden rounded-full bg-[#0b0d12]">
                <span
                  className={'block h-full rounded-full' + (selected.status === 'downloading' ? ' bar-shimmer' : '')}
                  style={{
                    width: `${Math.min(selected.progress * 100, 100)}%`,
                    background: 'linear-gradient(90deg, #8b5cf6, #a78bfa)',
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
                Seeds:{' '}
                <span className="text-green">{selected.seeds.connected}</span>
                {selected.seeds.total !== null ? `/${selected.seeds.total}` : ''}
              </span>
              <button
                className="btn-icon !h-6 !w-6 shrink-0"
                data-tip="Expandir painel de detalhes"
                aria-label="Expandir painel de detalhes"
                onClick={onToggle}
              >
                <ChevronUp size={13} />
              </button>
            </div>
          </>
        ) : (
          <>
            <Activity size={12} className="shrink-0 text-accent" />
            <span className="shrink-0 text-[11.5px] font-medium text-[var(--text-muted)]">Detalhes</span>
            <span className="min-w-0 flex-1 truncate text-[11px] text-[var(--text-faint)]">
              {t.noTorrentSelected}
            </span>
            <button
              className="btn-icon !h-6 !w-6 shrink-0"
              data-tip="Expandir painel de detalhes"
              aria-label="Expandir painel de detalhes"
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