import { useEffect, useRef } from 'react';
import { useAppStore, type Selection } from '../store/appStore';

/* ── seleção da lista de torrents ─────────────────────────────────────────

   A seleção mora no store, como um valor só (ids marcados + foco + âncora).
   Os hooks daqui são a única porta para mexer nela, e cada um tem uma regra
   só — assim as combinações (Ctrl+Shift, clique fora, arraste, menu) não se
   atropelam:

   - pressionar uma linha decide a seleção na hora (`useSelectionClick`);
   - soltar o clique no único marcado desmarca ele (`release`);
   - pressão fora da seleção desmarca tudo (`useSelectionDismiss`);
   - Shift não pode selecionar texto (`useShiftSelectionGuard`);
   - Ctrl+A / Esc (`useSelectionShortcuts`).

   Regra única que vale para todos: nada aparece marcado sem alguém clicar. */

export type ClickMode = 'single' | 'toggle' | 'range';

type ClickEvent = { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean };

/** Modo de seleção que um clique pede, a partir dos modificadores. */
function modeOf(event: ClickEvent): ClickMode {
  if (event.ctrlKey || event.metaKey) return 'toggle';
  if (event.shiftKey) return 'range';
  return 'single';
}

export function useSelectionClick(list: readonly string[]) {
  const selectTorrent = useAppStore((state) => state.selectTorrent);
  const selectTorrentAt = useAppStore((state) => state.selectTorrentAt);
  // O `click` só pode desmarcar uma linha que já estava marcada *antes* deste
  // gesto. Sem guardar isso no `pointerdown`, um clique normal marcaria a
  // linha e o próprio `click` a desmarcaria em seguida.
  const pressed = useRef<{ id: string; wasSole: boolean } | null>(null);

  return {
    /**
     * `pointerdown` da linha. Resolver a seleção aqui (e não no `click`) é o
     * que faz o clique-fora e o clique-na-linha serem uma batida só: o
     * dismiss roda antes, na captura, e esta chamada marca o que o usuário
     * pediu — sem a janela em que a seleção antiga some.
     */
    press: (id: string, event: ClickEvent & { button: number }) => {
      if (event.button !== 0) return;
      const current = useAppStore.getState().selection;
      pressed.current = {
        id,
        wasSole: current.ids.length === 1 && current.ids[0] === id,
      };
      selectTorrentAt(id, modeOf(event), list);
    },

    /**
     * `click` da linha. Um clique sem modificador no único torrent que já
     * estava marcado larga ele. Devolve true quando este `click` pertence ao
     * `pointerdown` que acabou de rodar — assim o fallback de teclado não
     * aplica a seleção duas vezes.
     */
    release: (id: string, event: ClickEvent) => {
      const gesture = pressed.current;
      pressed.current = null;
      if (!gesture || gesture.id !== id) return false;
      if (gesture.wasSole && modeOf(event) === 'single') {
        useAppStore.getState().clearSelection();
      }
      return true;
    },

    /** Arraste na linha: o clique que o segue não é um clique de seleção. */
    cancel: () => {
      pressed.current = null;
    },

    /** Botão direito: fora da seleção, o menu passa a valer só para a linha. */
    contextual: (id: string) => {
      if (!useAppStore.getState().selection.ids.includes(id)) selectTorrent(id);
    },
  };
}

/**
 * Pressão em qualquer lugar fora da seleção desmarca tudo, inclusive um
 * torrent único.
 *
 * Fica de fora: pressão com Ctrl/Shift (é sobre selecionar, não sobre
 * largar), roda de rolagem (chega como botão), linha já marcada (quem decide
 * ali é o próprio clique dela) e o que estiver dentro de
 * `[data-keeps-selection]` — menu de contexto, popover de etiqueta, toolbar
 * da lista e painel de detalhes agem sobre a seleção e precisam dela viva;
 * limpar no `pointerdown` faria o `click` chegar com a seleção vazia.
 */
export function useSelectionDismiss() {
  const clearSelection = useAppStore((state) => state.clearSelection);
  const selection = useAppStore((state) => state.selection);
  const latest = useRef<Selection>(selection);
  latest.current = selection;

  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 0 && event.button !== 2) return;
      if (event.ctrlKey || event.metaKey || event.shiftKey) return;
      const current = latest.current;
      if (current.ids.length === 0) return;
      const target = event.target as Element | null;
      if (!target || typeof target.closest !== 'function') return;
      if (target.closest('[data-keeps-selection]')) return;
      const row = target.closest('[data-torrent-row]');
      if (row && current.ids.includes(row.getAttribute('data-torrent-row') ?? '')) return;
      clearSelection();
    };
    // Captura: roda antes do clique da linha, que então parte do zero.
    window.addEventListener('pointerdown', onPointerDown, true);
    return () => window.removeEventListener('pointerdown', onPointerDown, true);
  }, [clearSelection]);
}

/**
 * Shift+clique não pode selecionar texto: com Shift apertado o webview entra
 * em modo de seleção e o clique arrasta os spans da linha. A classe no
 * `<html>` desliga a seleção de texto enquanto a tecla está pressionada; o
 * `dragstart` nativo das linhas é bloqueado no próprio componente.
 */
export function useShiftSelectionGuard() {
  useEffect(() => {
    const root = document.documentElement;
    const set = (down: boolean) => root.classList.toggle('st-shift', down);
    const onKeyDown = (event: KeyboardEvent) => event.key === 'Shift' && set(true);
    const onKeyUp = (event: KeyboardEvent) => event.key === 'Shift' && set(false);
    // Perder o foco com Shift apertado deixaria a classe presa.
    const onBlur = () => set(false);
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
      window.removeEventListener('blur', onBlur);
      set(false);
    };
  }, []);
}

/**
 * Ctrl+A marca tudo o que está visível (e desmarca quando já está tudo), Esc
 * desmarca tudo. Válido fora de campos de texto.
 */
export function useSelectionShortcuts(list: readonly string[]) {
  const listRef = useRef(list);
  listRef.current = list;

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return;
      const store = useAppStore.getState();
      if (event.key === 'Escape') store.clearSelection();
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'a') {
        event.preventDefault();
        store.selectAllVisible(listRef.current);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);
}