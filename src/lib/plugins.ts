//! Tipos e chamadas de IPC da base de plugins.

import { invoke } from '@tauri-apps/api/core';

export interface PluginInfo {
  id: string;
  name: string;
  version: string;
  description: string;
  author: string;
  enabled: boolean;
  permissions: string[];
  path: string;
  error: string | null;
}

export interface PluginLogLine {
  at: number;
  plugin: string;
  level: string;
  message: string;
}

export interface PluginAction {
  pluginId: string;
  pluginName: string;
  id: string;
  label: string;
  openPanel: boolean;
}

/** Botão que um plugin adiciona à interface do app (ex.: barra da lista). */
export interface PluginUiContribution {
  pluginId: string;
  id: string;
  slot: string;
  /** Nome legado (compat) OU caminho de asset dentro do pacote do plugin (ex.: "ui/icon.svg"). */
  icon: string;
  /** Data URI resolvida pelo host quando `icon` é um asset do pacote. */
  iconUrl?: string;
  label: string;
  /** como o botão se destaca: '' | 'active' (azul) | 'alert' (âmbar) | 'danger' (vermelho) */
  state: string;
  /** texto curto ao lado do ícone (ex.: 'Off', 'Strict'); vazio = só o ícone */
  text: string;
  /** geometria do painel ancorado que abre do botão — o plugin decide:
   *  w/h em px (0 = padrão do app), align: '' (centro) | 'start' | 'end' */
  panel: { w: number; h: number; align: string } | null;
}

export interface PluginTorrent {
  infoHash: string;
  name: string;
  magnet: string;
  savePath: string;
}

/** Plugin publicado no repositório da loja, cruzado com o que está instalado. */
export interface StorePlugin {
  id: string;
  name: string;
  version: string;
  description: string;
  author: string;
  permissions: string[];
  installed: boolean;
  installedVersion: string | null;
  enabled: boolean;
  updateAvailable: boolean;
}

export const pluginsApi = {
  list: () => invoke<PluginInfo[]>('plugins_list'),
  setEnabled: (id: string, enabled: boolean) =>
    invoke<PluginInfo[]>('plugins_set_enabled', { id, enabled }),
  reload: () => invoke<PluginInfo[]>('plugins_reload'),
  root: () => invoke<string>('plugins_root'),
  openDir: () => invoke<void>('plugins_open_dir'),
  bundle: (id: string) => invoke<string>('plugin_bundle', { id }),
  resolveIcon: (id: string, icon: string) => invoke<string>('plugin_resolve_icon', { id, icon }),
  call: (pluginId: string, method: string, args?: unknown) =>
    invoke<unknown>('plugin_call', { pluginId, method, args: args ?? null }),
  logs: () => invoke<PluginLogLine[]>('plugins_logs'),
  /** Catálogo do GitHub; `force` ignora o cache de 10 min do host. */
  store: (force = false) => invoke<StorePlugin[]>('plugin_store_list', { force }),
  /** Baixa e instala/atualiza um plugin da loja. */
  installFromStore: (id: string) => invoke<PluginInfo[]>('plugin_store_install', { id }),
  /** Exclui a pasta do plugin (e o storage dele). */
  remove: (id: string) => invoke<PluginInfo[]>('plugins_remove', { id }),
};

/** Rótulos em português para as permissões do manifesto. */
export const permissionLabel: Record<string, { title: string; hint: string }> = {
  'torrents:read': { title: 'Ler torrents', hint: 'nome, progresso, velocidades e caminhos' },
  'torrents:control': { title: 'Controlar torrents', hint: 'pausar, retomar e remover' },
  'torrents:add': { title: 'Adicionar torrents', hint: 'a partir de magnet ou arquivo .torrent' },
  storage: { title: 'Guardar dados', hint: 'preferências do próprio plugin' },
  notifications: { title: 'Notificar', hint: 'avisos dentro do app' },
  'ui:contribute': { title: 'Contribuir com a interface', hint: 'itens no menu de contexto e botões na barra da lista' },
  'network:guard': {
    title: 'IP Guardian',
    hint: 'controlar o kill-switch do motor (túnel/VPN, pausar tráfego ao cair)',
  },
};