import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { ask, open, save } from '@tauri-apps/plugin-dialog';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { check, type Update } from '@tauri-apps/plugin-updater';
import type { LinkStatus, PendingSource, RecheckReport, Settings, Snapshot, Torrent, TorrentDetails, TorrentPreview } from './types';

export function isDesktop(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export interface AppUpdateInfo {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  release_url: string | null;
}

/**
 * A atualização que a interface mostrou. Guardar o objeto do `check()` evita
 * refazer a consulta no clique: o que a pessoa viu na pílula é o que instala,
 * mesmo que a rede caia ou o `latest.json` mude entre o aviso e o clique.
 */
let pendingUpdate: Update | null = null;

export const engineApi = {
  /** A janela nasce oculta; avisa o Rust quando o primeiro frame já pintou. */
  ready: () => invoke<void>('frontend_ready'),
  snapshot: () => invoke<Snapshot>('get_snapshot'),
  /** Arquivos, trackers e mapa de peças de um torrent (só o painel pede). */
  details: (infoHash: string) => invoke<TorrentDetails>('get_torrent_details', { infoHash }),
  addMagnet: (magnet: string) => invoke<Torrent>('add_magnet', { magnet }),
  addTorrentFile: (path: string) => invoke<Torrent>('add_torrent_file', { path }),
  previewTorrent: (kind: 'magnet' | 'file', source: string) =>
    invoke<TorrentPreview>('preview_torrent', { kind, source }),
  addTorrentSelected: (
    kind: 'magnet' | 'file',
    source: string,
    outputFolder: string,
    onlyFiles: number[] | null,
    start: boolean,
  ) =>
    invoke<Torrent>('add_torrent_selected', {
      kind,
      source,
      outputFolder,
      onlyFiles,
      start,
    }),
  pause: (infoHash: string) => invoke<void>('pause_torrent', { infoHash }),
  resume: (infoHash: string) => invoke<void>('resume_torrent', { infoHash }),
  forceStart: (infoHash: string) => invoke<void>('force_start_torrent', { infoHash }),
  recheck: (infoHash: string) => invoke<RecheckReport>('recheck_torrent', { infoHash }),
  remove: (infoHash: string, deleteFiles: boolean) =>
    invoke<void>('remove_torrent', { infoHash, deleteFiles }),
  setFileSelection: (infoHash: string, fileIndices: number[]) =>
    invoke<void>('set_file_selection', { infoHash, fileIndices }),
  setTags: (infoHash: string, tags: string[]) => invoke<void>('set_tags', { infoHash, tags }),
  setSeedingRules: (infoHash: string, ratio: number, minutes: number) =>
    invoke<void>('set_seeding_rules', { infoHash, ratio, minutes }),
  /** Move os dados para outra pasta; o motor reabre o torrent no destino. */
  moveTorrent: (infoHash: string, destination: string) =>
    invoke<Snapshot>('move_torrent', { infoHash, destination }),
  /** Grava o .torrent original no caminho escolhido. */
  exportTorrent: (infoHash: string, path: string) =>
    invoke<void>('export_torrent', { infoHash, path }),
  saveSettings: (settings: Settings, restart = false) =>
    invoke<Snapshot>('save_settings', { settings, restart }),
  restartEngine: () => invoke<Snapshot>('restart_engine'),
  pendingSources: () => invoke<PendingSource[]>('get_pending_sources'),
  clearPendingSources: () => invoke<void>('clear_pending_sources'),
  pushSources: (sources: string[]) => invoke<PendingSource[]>('push_sources', { sources }),
  applyLiveSettings: (maxActiveDownloads: number) =>
    invoke<Snapshot>('apply_live_settings', { maxActiveDownloads }),
  /** Limites globais em KB/s (0 = sem limite); o motor aplica sem reiniciar. */
  setSpeedLimits: (download: number, upload: number) =>
    invoke<Snapshot>('set_speed_limits', { download, upload }),
  getAppVersion: () => invoke<string>('get_app_version'),
  getLinkStatus: () => invoke<LinkStatus>('get_link_status'),
  /** Mantém bandeja e notificações nativas no idioma da interface. */
  setLanguage: (locale: string) => invoke<void>('set_language', { locale }),
  /** Tema resolvido: fundo da janela e prefers-color-scheme dos plugins. */
  setTheme: (theme: 'dark' | 'light') => invoke<void>('set_theme', { theme }),
  checkAppUpdate: async (): Promise<AppUpdateInfo | null> => {
    if (!isDesktop()) return null;
    try {
      const update = await check();
      pendingUpdate = update ?? null;
      if (!update) return null;
      return {
        current_version: update.currentVersion,
        latest_version: update.version,
        update_available: true,
        release_url: null,
      };
    } catch (e) {
      console.warn('Falha ao verificar atualização (updater):', e);
      throw e;
    }
  },
  installAppUpdate: async () => {
    if (!isDesktop()) return;
    // Usa o que foi mostrado; só consulta de novo se a pílula nunca checou.
    const update = pendingUpdate ?? (await check());
    if (!update) return;
    try {
      await update.downloadAndInstall();
      // Instalado (ou baixado): a próxima checagem não pode reoferecer o
      // mesmo update já aplicado.
      pendingUpdate = null;
    } catch (e) {
      // Falhou no meio: mantém guardado para permitir tentar de novo pelo
      // mesmo botão, sem depender de uma nova consulta.
      throw e;
    }
  },
  openExternalUrl: (url: string) => invoke<void>('open_external_url', { url }),
  subscribe: (callback: (snapshot: Snapshot) => void): Promise<UnlistenFn> =>
    listen<Snapshot>('engine:snapshot', (event) => callback(event.payload)),
  subscribePendingSources: (callback: (sources: PendingSource[]) => void): Promise<UnlistenFn> =>
    listen<PendingSource[]>('engine:pending-sources', (event) => callback(event.payload)),
  /**
   * Arrastar-e-soltar nativo. `onHover` recebe os caminhos do "enter" e `null`
   * quando o arrasto sai da janela ou termina; `onDrop` só chama com a lista
   * de caminhos completa.
   */
  onFileDrag: (
    onHover: (paths: string[] | null) => void,
    onDrop: (paths: string[]) => void,
  ): Promise<UnlistenFn> =>
    getCurrentWebview().onDragDropEvent((event) => {
      const payload = event.payload;
      if (payload.type === 'enter') onHover(payload.paths);
      else if (payload.type === 'drop') {
        onHover(null);
        onDrop(payload.paths);
      } else if (payload.type === 'leave') {
        onHover(null);
      }
    }),
  pickTorrentFile: () =>
    open({ multiple: false, directory: false, filters: [{ name: 'Torrent', extensions: ['torrent'] }] }),
  pickDirectory: () => open({ multiple: false, directory: true }),
  /** Diálogo "salvar como" do arquivo .torrent exportado. */
  saveTorrentFile: (options: { name: string }) =>
    save({
      defaultPath: options.name,
      filters: [{ name: 'Torrent', extensions: ['torrent'] }],
    }),
  reveal: (path: string) => revealItemInDir(path),
  /** Pergunta de verdade: devolve true/false. Nunca use para só informar. */
  ask: (text: string, title: string) => ask(text, { title, kind: 'warning' }),
};
