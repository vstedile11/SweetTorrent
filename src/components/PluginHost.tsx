import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useAppStore } from '../store/appStore';
import { useT } from '../i18n/useT';
import { currentTheme, resolveTheme } from '../lib/theme';
import { pluginsApi, type PluginAction, type PluginInfo, type PluginUiContribution } from '../lib/plugins';
import {
  buildPluginDocument,
  deliver,
  pluginIdForSource,
  registerFrame,
  setPluginActionHandler,
} from '../lib/pluginBridge';
import { PluginToasts, type Toast } from './PluginToasts';

export type { PluginAction };

export interface PluginPanel {
  pluginId: string;
  title: string;
  /* definido = popover ancorado (desliza sob o botão que o abriu) em vez de
     modal central; geometria vem da contribuição do plugin (com clamps) */
  anchor?: { top: number; left: number; width: number; height: number };
  /* chave do botão que abriu — permite toggle ao clicar de novo */
  anchorKey?: string;
}


interface Message {
  __sweet?: string;
  id?: number;
  method?: string;
  args?: unknown;
  items?: { id?: unknown; label?: unknown; openPanel?: unknown; slot?: unknown; icon?: unknown; state?: unknown; text?: unknown; panel?: unknown }[];
}

interface Loaded {
  id: string;
  name: string;
  version: string;
  html: string;
  error?: string;
}

const ACTION_LIMIT = 12;
const UI_LIMIT = 8;

/**
 * Iframe de um plugin. O `ref` registra a janela assim que o elemento existe:
 * o plugin chama a API no primeiro script, muito antes do evento `load`.
 */
/**
 * srcdoc com o tema já escrito na tag <html>: assim o plugin nasce com a cor
 * certa em vez de piscar escuro antes da primeira mensagem do host.
 */
function stampTheme(html: string, theme: 'dark' | 'light'): string {
  if (/<html[^>]*data-theme/.test(html)) return html;
  if (html.includes('<html')) return html.replace('<html', `<html data-theme="${theme}"`);
  return `<script>document.documentElement.dataset.theme=${JSON.stringify(theme)};</script>${html}`;
}

function PluginFrame({ id, html }: { id: string; html: string }) {
  const bind = useCallback(
    (node: HTMLIFrameElement | null) => registerFrame(id, node ? node.contentWindow : null),
    [id],
  );
  const doc = useMemo(() => stampTheme(html, currentTheme()), [html]);
  return (
    <iframe
      ref={bind}
      title={`Plugin ${id}`}
      className='min-h-0 w-full flex-1 border-0 bg-[var(--panel)]'
      sandbox='allow-scripts'
      srcDoc={doc}
    />
  );
}

/**
 * Dono dos iframes de plugin.
 *
 * Cada plugin ligado tem um iframe permanente (nunca remontado, para não
 * perder estado): fechado ele fica `display:none`; aberto, vira o painel.
 * O documento roda em `sandbox="allow-scripts"` — origem opaca, sem acesso ao
 * app, sem IPC do Tauri e sem rede. A identidade do plugin vem do
 * `event.source` da mensagem, nunca de um campo que ele controle.
 */
/** Geometria do painel que o plugin pede — só números/strings controlados. */
function sanitizePanel(raw: unknown): { w: number; h: number; align: string } | null {
  if (!raw || typeof raw !== 'object') return null;
  const p = raw as { w?: unknown; h?: unknown; align?: unknown };
  const num = (v: unknown, min: number, max: number) =>
    typeof v === 'number' && Number.isFinite(v) ? Math.min(max, Math.max(min, Math.round(v))) : 0;
  const w = num(p.w, 280, 560);
  const h = num(p.h, 240, 760);
  const align = p.align === 'start' || p.align === 'end' ? p.align : '';
  return w || h || align ? { w, h, align } : null;
}

/** Ícone como asset do pacote (caminho relativo) vs. nome legado embutido no app. */
function isPluginAssetPath(icon: string): boolean {
  return /[\\/]/.test(icon) || /\.(svg|png|jpe?g|gif|webp|ico)$/i.test(icon);
}

export function PluginHost({
  panel,
  onPanel,
  onMenu,
  onUi,
}: {
  panel: PluginPanel | null;
  onPanel: (panel: PluginPanel | null) => void;
  onMenu: (actions: PluginAction[]) => void;
  onUi: (contribs: PluginUiContribution[]) => void;
}) {
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [docs, setDocs] = useState<Loaded[]>([]);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const menus = useRef(new Map<string, PluginAction[]>());
  const uis = useRef(new Map<string, PluginUiContribution[]>());
  const iconCache = useRef(new Map<string, string>());
  const loadedIds = useRef<string[]>([]);
  const menuRef = useRef(onMenu);
  menuRef.current = onMenu;
  const uiRef = useRef(onUi);
  uiRef.current = onUi;
  const panelRef = useRef(onPanel);
  panelRef.current = onPanel;

  // idioma do app vai até os plugins: reenviado quando o usuário troca e
  // quando um iframe novo nasce (deliver enfileira se a janela ainda não é
  // registrada; é idempotente — só atualiza sweet.locale)
  const locale = useAppStore((s) => s.ui.language);
  const themePref = useAppStore((s) => s.ui.theme);
  const t = useT();
  useEffect(() => {
    docs.forEach((doc) => deliver(doc.id, [{ __sweet: 'locale', value: locale }]));
  }, [locale, docs]);

  // tema resolvido segue o mesmo caminho: o plugin que quiser aderir lê
  // sweet.theme / sweet.onTheme ou usa [data-theme] no próprio CSS
  useEffect(() => {
    const value = resolveTheme(themePref);
    docs.forEach((doc) => deliver(doc.id, [{ __sweet: 'theme', value }]));
  }, [themePref, docs]);

  // lista de plugins ligados; recarrega quando algo muda no host
  useEffect(() => {
    const load = () => {
      void pluginsApi
        .list()
        .then((list) => setPlugins(list.filter((p) => p.enabled && p.error === null)))
        .catch(() => setPlugins([]));
    };
    load();
    window.addEventListener('plugins:changed', load);
    let unlisten: (() => void) | undefined;
    void listen('plugins:changed', load).then((fn) => {
      unlisten = fn;
    });
    return () => {
      window.removeEventListener('plugins:changed', load);
      unlisten?.();
    };
  }, []);

  // documento de cada plugin, já com a ponte do host injetada
  useEffect(() => {
    let cancelled = false;
    void Promise.all(
      plugins.map(async (plugin) => {
        try {
          const html = await pluginsApi.bundle(plugin.id);
          return {
            id: plugin.id,
            name: plugin.name,
            version: plugin.version,
            html: buildPluginDocument(html),
          };
        } catch (err) {
          return { id: plugin.id, name: plugin.name, version: plugin.version, html: '', error: String(err) };
        }
      }),
    ).then((loaded) => {
      if (cancelled) return;
      setDocs(loaded);
      // iframe que saiu de cena não pode mais receber ações (nem em nome de ninguém)
      for (const id of loadedIds.current) {
        if (!loaded.some((doc) => doc.id === id)) registerFrame(id, null);
      }
      loadedIds.current = loaded.map((doc) => doc.id);
      // plugin desligado some do menu de contexto e da interface
      for (const id of [...menus.current.keys()]) {
        if (!loaded.some((doc) => doc.id === id)) menus.current.delete(id);
      }
      for (const id of [...uis.current.keys()]) {
        if (!loaded.some((doc) => doc.id === id)) {
          uis.current.delete(id);
          for (const key of [...iconCache.current.keys()]) {
            if (key.startsWith(id + '::')) iconCache.current.delete(key);
          }
        }
      }
      menuRef.current([...menus.current.values()].flat());
      uiRef.current([...uis.current.values()].flat());
    });
    return () => {
      cancelled = true;
    };
  }, [plugins]);

  useEffect(() => {
    return () => {
      for (const id of [...menus.current.keys()]) registerFrame(id, null);
    };
  }, []);

  const byId = useRef(new Map<string, PluginInfo>());
  byId.current = new Map(plugins.map((p) => [p.id, p]));
  const docsRef = useRef<Loaded[]>([]);
  docsRef.current = docs;


  // mensagens vindas dos iframes
  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      const data = event.data as Message | null;
      if (!data || typeof data !== 'object') return;
      const source = event.source as Window | null;
      const pluginId = pluginIdForSource(source);
      if (!pluginId || !source) return;

      if (data.__sweet === 'call' && typeof data.id === 'number') {
        void pluginsApi
          .call(pluginId, String(data.method ?? ''), data.args)
          .then((value) => source.postMessage({ __sweet: 'reply', id: data.id, ok: true, value }, '*'))
          .catch((err) =>
            source.postMessage({ __sweet: 'reply', id: data.id, ok: false, error: String(err) }, '*'),
          );
        return;
      }

      if (data.__sweet === 'menu') {
        const items: PluginAction[] = (data.items ?? [])
          .filter((item) => {
            const id = item?.id;
            return typeof id === 'string' && id.length > 0 && id.length <= 64;
          })
          .filter((item) => typeof item?.label === 'string' && (item.label as string).trim().length > 0)
          .slice(0, ACTION_LIMIT)
          .map((item) => ({
            pluginId,
            pluginName: byId.current.get(pluginId)?.name ?? pluginId,
            id: item.id as string,
            label: (item.label as string).trim().slice(0, 48),
            openPanel: item.openPanel === true,
          }));
        menus.current.set(pluginId, items);
        menuRef.current([...menus.current.values()].flat());
        return;
      }

      // contribuições de interface: botões que o plugin adiciona aos slots do app
      if (data.__sweet === 'ui') {
        const base: PluginUiContribution[] = (data.items ?? [])
          .filter((item) => {
            const id = item?.id;
            const slot = item?.slot;
            return (
              typeof id === 'string' && id.length > 0 && id.length <= 64 &&
              typeof slot === 'string' && slot.length > 0 && slot.length <= 32
            );
          })
          .filter((item) => typeof item?.label === 'string' && (item.label as string).trim().length > 0)
          .slice(0, UI_LIMIT)
          .map((item) => ({
            pluginId,
            id: item.id as string,
            slot: item.slot as string,
            icon: typeof item.icon === 'string' ? (item.icon as string).trim().slice(0, 96) : '',
            label: (item.label as string).trim().slice(0, 48),
            state: item.state === 'active' || item.state === 'alert' || item.state === 'danger' ? item.state : '',
            text: typeof item.text === 'string' ? (item.text as string).trim().slice(0, 24) : '',
            panel: sanitizePanel(item.panel),
          }));
        void (async () => {
          const items = await Promise.all(
            base.map(async (item) => {
              const icon = item.icon;
              // Caminho de asset do pacote (ex.: "ui/icon.svg") -> resolve no host.
              // Nomes legados (ex.: "shield") seguem sem resolução (compat).
              if (icon && isPluginAssetPath(icon)) {
                const cacheKey = pluginId + '::' + icon;
                const cached = iconCache.current.get(cacheKey);
                if (cached) return { ...item, iconUrl: cached };
                try {
                  const iconUrl = await pluginsApi.resolveIcon(pluginId, icon);
                  iconCache.current.set(cacheKey, iconUrl);
                  return { ...item, iconUrl };
                } catch {
                  // asset inválido/ausente: cai no nome legado / Plug no renderer
                  return item;
                }
              }
              return item;
            }),
          );
          // Só aplica se o plugin ainda está carregado.
          if (!loadedIds.current.includes(pluginId)) return;
          uis.current.set(pluginId, items);
          uiRef.current([...uis.current.values()].flat());
        })();
      }
    };

    window.addEventListener('message', onMessage);
    return () => window.removeEventListener('message', onMessage);
  }, []);

  // ação do menu de contexto: entrega ao iframe e, se pedido, abre o painel
  useEffect(() => {
    setPluginActionHandler((action) => {
      if (action.openPanel) panelRef.current({ pluginId: action.pluginId, title: action.label });
    });
    return () => setPluginActionHandler(null);
  }, []);

  // fechar o painel com Esc
  useEffect(() => {
    if (!panel) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') panelRef.current(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [panel]);

  // popover aberto fecha ao clicar fora (o botão-origem cuida do toggle via click)
  useEffect(() => {
    if (!panel?.anchor) return;
    const onDown = (event: PointerEvent) => {
      const target = event.target as Element | null;
      if (target?.closest?.('.plugin-popover, [data-plugin-ui]')) return;
      panelRef.current(null);
    };
    window.addEventListener('pointerdown', onDown, true);
    return () => window.removeEventListener('pointerdown', onDown, true);
  }, [panel]);

  const notify = useCallback((title: string, body: string) => {
    if (!title.trim()) return;
    setToasts((current) => {
      const id = (current[current.length - 1]?.id ?? 0) + 1;
      return [
        ...current.slice(-2),
        { id, title: title.trim().slice(0, 80), body: body.trim().slice(0, 400), tone: 'info' },
      ];
    });
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<{ plugin: string; title: string; body: string }>('plugins:notify', (event) => {
      notify(event.payload.title, event.payload.body);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => unlisten?.();
  }, [notify]);

  return (
    <>
      {docs.map((doc) => {
        const open = panel?.pluginId === doc.id;
        const anchor = open ? panel?.anchor : undefined;
        return (
          <div
            key={doc.id}
            className={
              open
                ? anchor
                  ? 'fixed inset-0 z-40'
                  : 'fixed inset-0 z-40 flex items-center justify-center p-6'
                : 'hidden'
            }
          >
            {open && !anchor ? (
              <div className='absolute inset-0 scrim backdrop-blur-[2px]' onClick={() => onPanel(null)} />
            ) : null}
            <div
              className={
                'panel relative z-10 flex flex-col overflow-hidden shadow-modal' +
                (anchor ? ' plugin-popover rounded-field' : ' h-[min(620px,80vh)] w-[min(760px,92vw)]')
              }
              style={
                anchor
                  ? { position: 'fixed', top: anchor.top, left: anchor.left, width: anchor.width, height: anchor.height }
                  : undefined
              }
            >
              <div className='flex items-center gap-2.5 border-b border-line px-5 py-3'>
                <div className='flex min-w-0 flex-1 items-center gap-2.5'>
                  <span className='truncate text-[13.5px] font-semibold text-paper'>{doc.name}</span>
                  {doc.version ? (
                    <span className='shrink-0 text-[10.5px] text-[var(--text-faint)]'>v{doc.version}</span>
                  ) : null}
                </div>
                <button
                  className='btn-icon'
                  aria-label={t.close}
                  onClick={() => onPanel(null)}
                  disabled={!open}
                >
                  ✕
                </button>
              </div>
              {doc.error ? (
                <div className='flex flex-1 items-center justify-center px-6 text-center text-[12px] text-coral'>
                  {doc.error}
                </div>
              ) : (
                <PluginFrame id={doc.id} html={doc.html} />
              )}
            </div>
          </div>
        );
      })}

      <PluginToasts
        items={toasts}
        onDismiss={(id) => setToasts((list) => list.filter((toast) => toast.id !== id))}
      />
    </>
  );
}