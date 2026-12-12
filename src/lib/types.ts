export type TorrentStatus = 'downloading' | 'seeding' | 'paused' | 'checking' | 'error';

export interface TorrentFile {
  index: number;
  name: string;
  path: string;
  size: number;
  downloaded: number;
  wanted: boolean;
}

export interface PreviewFile {
  index: number;
  path: string;
  size: number;
}

export interface TorrentPreview {
  infoHash: string;
  name: string;
  totalSize: number;
  isFolder: boolean;
  files: PreviewFile[];
}

/** O que o sistema entregou: magnet ou caminho de .torrent. */
/** O que o recheck encontrou no disco antes de mandar o motor verificar. */
export interface RecheckReport {
  folder: string;
  totalBytes: number;
  presentBytes: number;
  missing: string[];
  incomplete: string[];
}

export interface PendingSource {
  kind: 'magnet' | 'file';
  value: string;
}

export interface PeerCounts {
  connected: number;
  /** null when the engine cannot know the total (e.g. seeds reported by trackers). */
  total: number | null;
  tcp: number;
  utp: number;
  socks: number;
  connecting: number;
  queued: number;
  dead: number;
  notNeeded: number;
  steals: number;
}

export interface TrackerInfo {
  url: string;
}

/**
 * Mapa de peças reduzido a faixas contíguas, como o motor manda para as barras
 * do painel de detalhes. Todos os números são contados peça a peça pelo chunk
 * tracker e pelos bitfields dos peers conectados.
 */
export interface PieceMap {
  /** Peças totais do torrent. */
  totalPieces: number;
  /** Peças representadas em cada faixa (a soma é o total). */
  pieces: number[];
  /** Quantas dessas peças já temos (verificadas). */
  have: number[];
  /** Quantas dessas peças algum peer conectado anunciou. */
  sources: number[];
  /** Dentre as que temos, quantas outros peers também têm. */
  common: number[];
  /** Quanto da faixa já baixamos em quintos de uma peça (0..=5·sheets). */
  downloadedBucket: number[];
  /** Bytes de uma peça da faixa. */
  pieceBytes: number[];
}

export interface Torrent {
  id: number;
  infoHash: string;
  name: string;
  magnet: string;
  size: number; // bytes
  downloaded: number;
  uploaded: number;
  /** Progresso de download real (0..1). É o que a barra de detalhes mostra. */
  progress: number; // 0..1
  /** Progresso da verificação de integridade (0..1); 0 fora dela. */
  checkProgress: number; // 0..1
  status: TorrentStatus;
  downloadRate: number; // bytes/s
  uploadRate: number; // bytes/s
  etaSeconds: number | null;
  peers: PeerCounts;
  seeds: PeerCounts;
  /** Pausado pelo usuário (a fila de downloads não retoma sozinha). */
  userPaused: boolean;
  /** Esperando uma vaga na fila de downloads. */
  queued: boolean;
  /** Bytes relidos do disco para checar dados; null quando o torrent ainda não começou. */
  checkedBytes: number | null;
  /** Tempo médio por piece concluída (ms); null quando nada foi baixado ainda. */
  averagePieceMs: number | null;
  ratio: number;
  addedAt: number; // ms
  completedAt: number | null; // ms
  savePath: string;
  tags: string[];
  error: string | null;
  /** Regras de semeadura efetivas (próprias ou herdadas do global). */
  seedRatioLimit: number;
  seedTimeLimitMinutes: number;
  /** 0 quando não há regra de tempo ativa. */
  seedTimeLimitSeconds: number;
  /** Segundos já semeados desde que o download terminou. */
  seedingSeconds: number;
  /** Parado automaticamente por uma regra de semeadura. */
  seedingDone: boolean;
}

/**
 * Dados pesados de um torrent, buscados sob demanda pelo painel de detalhes.
 * Ficam fora do snapshot de 1 s para a lista não carregar a biblioteca inteira.
 */
export interface TorrentDetails {
  infoHash: string;
  files: TorrentFile[];
  trackers: TrackerInfo[];
  /** Peças que já temos e disponibilidade entre os peers (barras do painel). */
  pieceMap: PieceMap;
}

export interface TorrentCounts {
  all: number;
  downloading: number;
  seeding: number;
  paused: number;
  checking: number;
  error: number;
}

export interface GlobalStats {
  downloadRate: number;
  uploadRate: number;
  downloaded: number;
  uploaded: number;
  torrents: TorrentCounts;
  dhtNodes: number | null;
  port: number | null;
}

export interface SpeedPoint {
  t: number; // timestamp ms
  down: number;
  up: number;
}

export interface Settings {
  /** Versão do esquema de settings (migração automática no backend). */
  version: number;
  downloadDir: string;
  maxDownloadSpeed: number; // KB/s, 0 = unlimited
  maxUploadSpeed: number; // KB/s, 0 = unlimited
  listenPort: number;
  dht: boolean;
  lsd: boolean;
  upnp: boolean;
  ipv6: boolean;
  utp: boolean;
  maxPeersPerTorrent: number; // 0 = padrão do motor (500)
  proxyUrl: string;
  blocklistPath: string;
  /** Torrents baixando ao mesmo tempo; 0 = sem limite. */
  maxActiveDownloads: number;
  /** Fechar a janela esconde para a bandeja em vez de encerrar o app. */
  closeToTray: boolean;
  /** Parar de semear ao atingir este ratio; 0 = nunca. */
  seedRatioLimit: number;
  /** Parar depois deste tempo semeando, em minutos; 0 = nunca. */
  seedTimeLimitMinutes: number;
  /** Avisar pelo sistema quando um download terminar. */
  notifyOnComplete: boolean;
  /** O que fazer quando todos os downloads terminarem. */
  onCompleteAction: 'none' | 'openFolder' | 'sleep' | 'shutdown' | 'quit';
  // SweetTorrent Link (acesso remoto)
  linkEnabled: boolean;
  linkPort: number;
  linkBindLan: boolean;
  linkToken: string;
  linkHttps: boolean;
}

export type EngineState = 'starting' | 'ready' | 'error' | 'unavailable';

export interface EngineStatus {
  state: EngineState;
  message: string | null;
  version: string;
}

export interface Snapshot {
  engine: EngineStatus;
  torrents: Torrent[];
  stats: GlobalStats;
  settings: Settings;
  /** Configurações salvas que só passam a valer quando o motor reiniciar. */
  pendingRestart: string[];
}

export type FilterId = 'all' | 'downloading' | 'seeding' | 'paused' | 'error';

export interface LinkStatus {
  enabled: boolean;
  running: boolean;
  bind: string;
  port: number;
  token: string;
  localUrl: string | null;
  lanUrl: string | null;
  error: string | null;
}
