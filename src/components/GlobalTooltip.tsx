import { useEffect, useRef, useState } from 'react';

/* Tooltip global estilo do app: um único elemento fixo. Por padrão ancora no
   elemento [data-tip]; com data-tip-follow="side"|"above" ancora no cursor
   (usado nos divisores de painel, que são faixas longas demais pra ancorar
   no próprio rect). */

interface TipState {
  text: string;
  left: number;
  top: number;
  transform: string;
}

export function GlobalTooltip() {
  const [tip, setTip] = useState<TipState | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const target = useRef<HTMLElement | null>(null);
  // elemento clicado fica suprimido até o ponteiro sair dele (clique ou
  // clique+arrasto no divisor não devem fazer a tooltip reaparecer embaixo do mouse)
  const suppressed = useRef<HTMLElement | null>(null);
  const timer = useRef<number | null>(null);
  const shown = useRef(false);
  const mouse = useRef({ x: 0, y: 0 });

  const place = (el: HTMLElement): TipState | null => {
    const text = el.dataset.tip?.trim();
    if (!text) return null;
    const h = ref.current?.offsetHeight ?? 25;
    const w = ref.current?.offsetWidth ?? Math.min(340, text.length * 7 + 16);
    const follow = el.dataset.tipFollow;
    const { x: mx, y: my } = mouse.current;

    if (follow === 'side') {
      // ao lado do mouse; vira pro lado de cá se bater na borda direita
      const flip = mx + 14 + w + 8 > window.innerWidth;
      return flip
        ? { text, left: mx - 14, top: my, transform: 'translate(-100%, -50%)' }
        : { text, left: mx + 14, top: my, transform: 'translate(0, -50%)' };
    }
    if (follow === 'above') {
      // acima do mouse; vira pra baixo se não couber
      const left = Math.min(window.innerWidth - w / 2 - 8, Math.max(w / 2 + 8, mx));
      return my - h - 16 < 4
        ? { text, left, top: my + 14, transform: 'translate(-50%, 0)' }
        : { text, left, top: my - 14, transform: 'translate(-50%, -100%)' };
    }
    const r = el.getBoundingClientRect();
    let x = r.left + r.width / 2;
    x = Math.min(window.innerWidth - w / 2 - 8, Math.max(w / 2 + 8, x));
    const below = r.top - h - 10 < 4;
    return {
      text,
      left: x,
      top: below ? r.bottom + 10 : r.top - 10,
      transform: below ? 'translate(-50%, 0)' : 'translate(-50%, -100%)',
    };
  };

  useEffect(() => {
    const clear = () => {
      if (timer.current !== null) {
        window.clearTimeout(timer.current);
        timer.current = null;
      }
    };
    const hide = () => {
      clear();
      shown.current = false;
      target.current = null;
      setTip(null);
    };
    const onOver = (e: MouseEvent) => {
      const el = (e.target as HTMLElement | null)?.closest?.('[data-tip]') as HTMLElement | null;
      if (!el || !el.dataset.tip?.trim()) {
        suppressed.current = null;
        hide();
        return;
      }
      if (el === suppressed.current) return;
      if (el === target.current && shown.current) return;
      target.current = el;
      shown.current = false;
      clear();
      timer.current = window.setTimeout(() => {
        shown.current = true;
        setTip(place(el));
      }, 220);
    };
    const onMove = (e: MouseEvent) => {
      mouse.current = { x: e.clientX, y: e.clientY };
      // tooltips ancorados no cursor acompanham o mouse ao vivo
      if (target.current && shown.current && target.current.dataset.tipFollow) {
        setTip(place(target.current));
      }
    };
    const onOut = (e: MouseEvent) => {
      // saiu do elemento suprimido de verdade → ele pode voltar a mostrar.
      // botões pressionados = arrasto em curso → mantém suprimido
      const el = suppressed.current;
      if (!el || e.buttons !== 0) return;
      const to = e.relatedTarget as Node | null;
      if (!to || !el.contains(to)) suppressed.current = null;
    };
    const onDown = (e: Event) => {
      const el = (e.target as HTMLElement | null)?.closest?.('[data-tip]') as HTMLElement | null;
      if (el) suppressed.current = el;
      hide();
    };
    window.addEventListener('mouseover', onOver, true);
    window.addEventListener('mousemove', onMove, true);
    window.addEventListener('mouseout', onOut, true);
    // pointerdown dispara mesmo quando o handler do elemento o cancela com
    // preventDefault (é justo o caso dos divisores, que matam o mousedown)
    window.addEventListener('pointerdown', onDown, true);
    window.addEventListener('mousedown', onDown, true);
    window.addEventListener('scroll', hide, true);
    return () => {
      window.removeEventListener('mouseover', onOver, true);
      window.removeEventListener('mousemove', onMove, true);
      window.removeEventListener('mouseout', onOut, true);
      window.removeEventListener('pointerdown', onDown, true);
      window.removeEventListener('mousedown', onDown, true);
      window.removeEventListener('scroll', hide, true);
      clear();
    };
  }, []);

  return (
    <div
      ref={ref}
      className="app-tooltip"
      data-visible={tip ? '1' : '0'}
      style={
        tip
          ? { left: tip.left, top: tip.top, transform: tip.transform }
          : { left: -9999, top: -9999 }
      }
      aria-hidden
    >
      {tip?.text ?? ''}
    </div>
  );
}
