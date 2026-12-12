import { getCurrentLocale, getMessages, localeTag, type Locale, type Messages } from '../i18n';

export function formatBytes(bytes: number, decimals = 1): string {
  if (bytes <= 0 || !Number.isFinite(bytes)) return '0 B';
  const k = 1024;
  const sizes = ['B', 'KB', 'MB', 'GB', 'TB'];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(k)), sizes.length - 1);
  const value = bytes / Math.pow(k, i);
  const d = i === 0 ? 0 : value >= 100 ? 0 : value >= 10 ? 1 : decimals;
  return `${value.toFixed(d)} ${sizes[i]}`;
}

export function formatSpeed(bytesPerSec: number): string {
  if (bytesPerSec <= 0 || !Number.isFinite(bytesPerSec)) return '0 B/s';
  return `${formatBytes(bytesPerSec)}/s`;
}

/* Os limites globais são guardados no motor em KB/s (bytes), mas a interface
   fala em Mb/s (bits), a unidade com que as pessoas conhecem a própria linha.
   1 Mb/s = 128 KB/s exato, e é essa a única conversão usada no app. */

/** KB/s do motor → Mb/s para exibir (duas casas no máximo, sem zero sobrando). */
export function kbpsToMbps(kbps: number): number {
  return Math.round((kbps / 128) * 100) / 100;
}

/** Mb/s digitado → KB/s inteiro do motor. */
export function mbpsToKbps(mbps: number): number {
  if (!Number.isFinite(mbps) || mbps <= 0) return 0;
  return Math.max(0, Math.round(mbps * 128));
}

export function formatEta(seconds: number | null, locale: Locale = getCurrentLocale()): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) return '—';
  if (seconds === 0) return getMessages(locale).now;
  const s = Math.floor(seconds % 60);
  const m = Math.floor((seconds / 60) % 60);
  const h = Math.floor(seconds / 3600);
  if (h > 24) {
    const d = Math.floor(h / 24);
    const rh = h % 24;
    return `${d}d ${rh}h`;
  }
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m ${s}s`;
  return `${s}s`;
}

export function shortHash(hash: string, len = 10): string {
  if (!hash) return '—';
  if (hash.length <= len) return hash;
  return hash.slice(0, len);
}

export function formatPercent(value: number, decimals = 1): string {
  if (!Number.isFinite(value)) return '0%';
  const pct = value <= 1 ? value * 100 : value;
  return `${pct.toFixed(decimals)}%`;
}

export function formatDate(ts: number | null | undefined, locale: Locale = getCurrentLocale()): string {
  if (!ts) return '—';
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return '—';
  return d.toLocaleString(localeTag(locale), {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function statusTone(
  status: string,
  msgs: Messages = getMessages(getCurrentLocale()),
): { label: string; tone: 'mint' | 'accent' | 'amber' | 'danger' | 'muted' } {
  switch (status) {
    case 'downloading': return { label: msgs.statusDownloading, tone: 'mint' };
    case 'seeding': return { label: msgs.statusSeeding, tone: 'accent' };
    case 'paused': return { label: msgs.statusPaused, tone: 'muted' };
    case 'checking': return { label: msgs.statusChecking, tone: 'amber' };
    case 'queued': return { label: msgs.statusQueued, tone: 'muted' };
    case 'error': return { label: msgs.statusError, tone: 'danger' };
    case 'metadata': return { label: msgs.statusMetadata, tone: 'amber' };
    default: return { label: status, tone: 'muted' };
  }
}
