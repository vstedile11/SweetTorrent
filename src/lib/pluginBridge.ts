//! Ponte entre o app e o código do plugin.
//!
//! O plugin roda num iframe `sandbox="allow-scripts"` (origem opaca): ele não
//! enxerga a interface do app, não tem IPC do Tauri e não fala com a rede. Tudo
//! o que ele faz é `parent.postMessage` para cá, e o host resolve o id do
//! plugin pelo `event.source` — nunca por um campo que o plugin controle.

import type { PluginAction, PluginTorrent } from './plugins';


/** Janela de cada iframe, registrada pelo host assim que o elemento monta. */
const windows = new Map<string, Window>();
/** Mensagens para plugins que ainda não têm iframe (ex.: acabou de ligar). */
const queued = new Map<string, unknown[]>();

/** Quem reage a uma ação de plugin (o host, que abre o painel). */
let actionHandler: ((action: PluginAction, torrent: PluginTorrent) => void) | null = null;

/**
 * Registra a janela do iframe de um plugin; `null` remove.
 *
 * Chamado no `ref` do iframe (antes de o documento rodar), porque o plugin
 * chama a API já no primeiro script — registrar no `load` chegaria tarde.
 */
export function registerFrame(pluginId: string, win: Window | null) {
  if (!win) {
    windows.delete(pluginId);
    return;
  }
  windows.set(pluginId, win);
  const pending = queued.get(pluginId);
  if (pending) {
    queued.delete(pluginId);
    pending.forEach((message) => win.postMessage(message, '*'));
  }
}

/** Entrega mensagens ao plugin, se ele já tiver iframe; senão, guarda. */
export function deliver(pluginId: string, messages: unknown[]) {
  const target = windows.get(pluginId);
  if (!target) {
    queued.set(pluginId, [...(queued.get(pluginId) ?? []), ...messages]);
    return;
  }
  messages.forEach((message) => target.postMessage(message, '*'));
}

export function setPluginActionHandler(
  handler: ((action: PluginAction, torrent: PluginTorrent) => void) | null,
) {
  actionHandler = handler;
}

/** Id do plugin dono de um iframe — a única fonte de identidade aceita. */
export function pluginIdForSource(source: Window | null): string | null {
  if (!source) return null;
  for (const [id, win] of windows) {
    if (win === source) return id;
  }
  return null;
}

/** Entrega uma ação ao plugin e avisa o host (que decide abrir o painel). */
export function runPluginAction(action: PluginAction, torrent: PluginTorrent) {
  const message = {
    __sweet: 'action',
    actionId: action.id,
    torrent: {
      infoHash: torrent.infoHash,
      name: torrent.name,
      magnet: torrent.magnet,
      savePath: torrent.savePath,
    },
  };

  // plugin ainda carregando: a ação espera o documento chegar
  deliver(action.pluginId, [message]);
  actionHandler?.(action, torrent);
}

/**
 * CSS base do documento do plugin. Os tokens são os mesmos do app: um plugin
 * que usa `var(--panel)`/`var(--text)` já vem pronto para os dois temas, e o
 * `data-theme` chega do host antes do primeiro frame (stampTheme).
 */
export const PLUGIN_BASE_CSS = `
  html, body { margin: 0; height: 100%; }
  *, *::before, *::after { box-sizing: border-box; }
  html {
    --panel: #0b0d11;
    --panel-2: #161a21;
    --panel-3: #1c212a;
    --line: #272e39;
    --text: #e7eaee;
    --text-muted: #8b939e;
    --text-faint: #5b636e;
    --accent: #a78bfa;
    --thumb: #2a2f38;
    color-scheme: dark;
  }
  html[data-theme='light'] {
    --panel: #ffffff;
    --panel-2: #f6f7fa;
    --panel-3: #eef1f6;
    --line: #dfe4ec;
    --text: #16191f;
    --text-muted: #5b6472;
    --text-faint: #8a92a0;
    --accent: #7c4dea;
    --thumb: #c8cfdd;
    color-scheme: light;
  }
  body {
    background: var(--panel);
    color: var(--text);
    font-family: 'Inter', 'Segoe UI', system-ui, sans-serif;
    font-size: 12.5px;
    -webkit-font-smoothing: antialiased;
  }
  a { color: var(--accent); }
  ::-webkit-scrollbar { width: 10px; height: 10px; }
  ::-webkit-scrollbar-thumb { background: var(--thumb); border-radius: 999px; }
  ::-webkit-scrollbar-track { background: transparent; }
`;

/**
 * Política do documento do plugin: só o que veio junto do plugin roda. Sem
 * rede, sem formulário, sem imagem remota — o iframe não tem como vazar nada.
 */
export const PLUGIN_CSP =
  "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; " +
  "img-src data:; font-src data:; media-src data:; connect-src 'none'; form-action 'none'";

/** Código injetado antes de qualquer script do plugin. */
export const PLUGIN_BRIDGE = String.raw`
(function () {
  var pending = new Map();
  var seq = 0;
  var actionListeners = [];
  var localeListeners = [];
  var themeListeners = [];

  function post(message) { parent.postMessage(message, '*'); }

  function call(method, args) {
    return new Promise(function (resolve, reject) {
      var id = ++seq;
      var timer = setTimeout(function () {
        if (pending.delete(id)) {
          var pt = window.sweet && window.sweet.locale === 'pt-BR';
          reject(new Error(pt ? 'o SweetTorrent não respondeu a ' + method : 'SweetTorrent did not respond to ' + method));
        }
      }, 20000);
      pending.set(id, {
        resolve: function (value) { clearTimeout(timer); resolve(value); },
        reject: function (error) { clearTimeout(timer); reject(error); },
      });
      post({ __sweet: 'call', id: id, method: method, args: args === undefined ? null : args });
    });
  }

  window.addEventListener('message', function (event) {
    var data = event.data;
    if (!data || typeof data !== 'object') return;
    if (data.__sweet === 'reply') {
      var waiter = pending.get(data.id);
      if (!waiter) return;
      pending.delete(data.id);
      if (data.ok) waiter.resolve(data.value);
      else waiter.reject(new Error(data.error || 'falha no host'));
      return;
    }
    if (data.__sweet === 'action') {
      actionListeners.forEach(function (listener) {
        try {
          listener({ actionId: data.actionId, torrent: data.torrent, payload: data.payload });
        } catch (error) {
          console.error(error);
        }
      });
      return;
    }
    if (data.__sweet === 'locale') {
      // idioma do app ('en' | 'pt-BR'); o host reenvia quando o usuário troca
      window.sweet.locale = typeof data.value === 'string' ? data.value : 'en';
      localeListeners.forEach(function (listener) {
        try {
          listener(window.sweet.locale);
        } catch (error) {
          console.error(error);
        }
      });
    }
    if (data.__sweet === 'theme') {
      // tema resolvido do app ('dark' | 'light'). Marcamos <html> do iframe
      // para o plugin poder seguir com CSS puro: :root[data-theme='light'].
      var theme = data.value === 'light' ? 'light' : 'dark';
      window.sweet.theme = theme;
      document.documentElement.dataset.theme = theme;
      themeListeners.forEach(function (listener) {
        try {
          listener(theme);
        } catch (error) {
          console.error(error);
        }
      });
    }
  });


  function torrents(hash) {
    return {
      list: function () { return call('torrents.list'); },
      get: function () { return call('torrents.get', { infoHash: hash }); },
      pause: function () { return call('torrents.pause', { infoHash: hash }); },
      resume: function () { return call('torrents.resume', { infoHash: hash }); },
      remove: function (deleteFiles) { return call('torrents.remove', { infoHash: hash, deleteFiles: !!deleteFiles }); },
    };
  }

  window.sweet = {
    version: 1,
    call: call,
    // idioma atual do app; 'en' até o host enviar o primeiro 'locale'
    locale: 'en',
    onLocale: function (listener) { localeListeners.push(listener); },
    // tema atual do app; 'dark' até o host enviar o primeiro 'theme'
    theme: document.documentElement.dataset.theme === 'light' ? 'light' : 'dark',
    onTheme: function (listener) { themeListeners.push(listener); },
    app: {
      info: function () { return call('app.info'); },
    },
    torrents: {
      list: function () { return call('torrents.list'); },
      get: function (hash) { return call('torrents.get', { infoHash: hash }); },
      from: torrents,
      pause: function (hash) { return call('torrents.pause', { infoHash: hash }); },
      resume: function (hash) { return call('torrents.resume', { infoHash: hash }); },
      remove: function (hash, deleteFiles) {
        return call('torrents.remove', { infoHash: hash, deleteFiles: !!deleteFiles });
      },
      add: function (source) { return call('torrents.add', { source: source }); },
    },
    storage: {
      get: function (key) { return call('storage.get', { key: key }); },
      set: function (key, value) { return call('storage.set', { key: key, value: value }); },
      remove: function (key) { return call('storage.delete', { key: key }); },
      list: function () { return call('storage.list'); },
    },
    notify: function (title, body) { return call('notify', { title: title, body: body || '' }); },
    log: function (message, level) { return call('log', { message: String(message), level: level || 'info' }); },
    menu: {
      // itens: [{ id, label, openPanel? }]
      set: function (items) { post({ __sweet: 'menu', items: items || [] }); },
    },
    ui: {
      // contribuições de interface do plugin; slots conhecidos: 'list-toolbar', 'search-toolbar'
      // itens: [{ slot, id, icon, label, state?, text?, panel? }]
      // icon: caminho de asset do pacote (ex.: 'ui/icon.svg', recomendado, torna o plugin autocontido)
      //       ou nome legado embutido no app ('shield','book','chart','clock','globe','power','sparkles','star','tag')
      // state: '' | 'active' | 'alert' | 'danger' — como o botão do app se destaca
      set: function (items) { post({ __sweet: 'ui', items: items || [] }); },
    },
    guardian: {
      // mecanismo de IP Guardian no host: o plugin é a interface de controle
      get: function () { return call('guardian.get'); },
      set: function (config) { return call('guardian.set', { config: config }); },
      status: function () { return call('guardian.status'); },
      interfaces: function () { return call('guardian.interfaces'); },
    },
    onAction: function (listener) { actionListeners.push(listener); },
  };
})();
`;

/** Monta o documento final. Nada precisar escapar: o iframe nasce vazio. */
export function buildPluginDocument(html: string): string {
  const head = [
    '<meta charset="utf-8">',
    `<meta http-equiv="Content-Security-Policy" content="${PLUGIN_CSP}">`,
    `<style>${PLUGIN_BASE_CSS}</style>`,
    `<script>${PLUGIN_BRIDGE}</script>`,
  ].join('');

  const match = /<head[^>]*>/i.exec(html);
  if (match) {
    const at = match.index + match[0].length;
    return html.slice(0, at) + head + html.slice(at);
  }
  return head + html;
}