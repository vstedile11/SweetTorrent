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

export function formatEta(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) return '—';
  if (seconds === 0) return 'agora';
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

export function formatDate(ts: number | null | undefined): string {
  if (!ts) return '—';
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return '—';
  return d.toLocaleString('pt-BR', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function statusTone(status: string): { label: string; tone: 'mint' | 'accent' | 'amber' | 'danger' | 'muted' } {
  switch (status) {
    case 'downloading': return { label: 'Baixando', tone: 'mint' };
    case 'seeding': return { label: 'Semeando', tone: 'accent' };
    case 'paused': return { label: 'Pausado', tone: 'muted' };
    case 'checking': return { label: 'Verificando', tone: 'amber' };
    case 'queued': return { label: 'Na fila', tone: 'muted' };
    case 'error': return { label: 'Erro', tone: 'danger' };
    case 'metadata': return { label: 'Metadados', tone: 'amber' };
    default: return { label: status, tone: 'muted' };
  }
}
