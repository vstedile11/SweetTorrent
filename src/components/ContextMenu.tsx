import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ChevronRight } from 'lucide-react';

export interface MenuItem {
  /** Desenha uma linha acima deste item (separa grupos, como plugins). */
  dividerBefore?: boolean;
  label: string;
  icon?: React.ReactNode;
  shortcut?: string;
  danger?: boolean;
  disabled?: boolean;
  onClick?: () => void;
  /** Submenu em cascata: abre ao passar o mouse, à direita do item. */
  children?: MenuItem[];
}

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value));

const panelClass =
  'rounded-field border border-white/[0.08] bg-panel-2/95 p-1 shadow-modal backdrop-blur-md';

function itemClass(item: MenuItem) {
  return (
    'flex w-full items-center gap-2.5 rounded-[9px] px-2.5 py-[7px] text-left text-[12px] transition-colors ' +
    (item.danger ? 'text-coral hover:bg-coral/15' : 'text-[#dfe4ea] hover:bg-panel-3') +
    (item.disabled ? ' pointer-events-none opacity-40' : '')
  );
}

/** Uma lista de itens; cada item com `children` abre um submenu no hover. */
function MenuItems({ items, onClose }: { items: MenuItem[]; onClose: () => void }) {
  const [open, setOpen] = useState<number | null>(null);

  return (
    <div onPointerLeave={() => setOpen(null)}>
      {items.map((item, index) => (
        <div
          key={index}
          className="relative"
          onPointerEnter={() => setOpen(item.children && !item.disabled ? index : null)}
        >
          {item.dividerBefore ? <div className="my-1 h-px bg-white/[0.07]" /> : null}
          <button
            type="button"
            role="menuitem"
            disabled={item.disabled}
            aria-haspopup={item.children ? 'menu' : undefined}
            aria-expanded={item.children ? open === index : undefined}
            onClick={() => {
              // Item com submenu só abre no hover; clique não dispara nada.
              if (item.children) return;
              onClose();
              item.onClick?.();
            }}
            className={itemClass(item) + (open === index ? ' bg-panel-3' : '')}
          >
            {item.icon ? (
              <span className="flex w-4 shrink-0 justify-center opacity-80">{item.icon}</span>
            ) : (
              <span className="w-4" />
            )}
            <span className="flex-1 truncate">{item.label}</span>
            {item.shortcut ? (
              <span className="shrink-0 text-[10px] text-[var(--text-faint)]">{item.shortcut}</span>
            ) : null}
            {item.children ? (
              <ChevronRight size={12} className="shrink-0 text-[var(--text-faint)]" />
            ) : null}
          </button>
          {open === index && item.children ? (
            <SubMenu items={item.children} onClose={onClose} />
          ) : null}
        </div>
      ))}
    </div>
  );
}

/**
 * Casca do submenu: aparece à direita do item, centralizada na altura dele.
 * Sem espaço à direita, abre para a esquerda; perto do topo/fundo, encosta na
 * borda da janela em vez de sair da tela.
 */
function SubMenu({ items, onClose }: { items: MenuItem[]; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ top: number; side: 'left' | 'right'; offset: number } | null>(null);

  useLayoutEffect(() => {
    const el = ref.current;
    const anchor = el?.parentElement;
    if (!el || !anchor) return;
    // o wrapper pode incluir o divisor; a referência visual é o botão, mas o
    // deslocamento é medido a partir do wrapper (posição absoluta do submenu)
    const target = anchor.querySelector('button') ?? anchor;
    const a = target.getBoundingClientRect();
    const base = anchor.getBoundingClientRect();
    const height = el.offsetHeight;
    const width = el.offsetWidth;
    const top = clamp(a.top + a.height / 2 - height / 2, 6, window.innerHeight - height - 6) - base.top;
    const side: 'left' | 'right' = a.right + 4 + width > window.innerWidth - 6 ? 'left' : 'right';
    setPos({ top, side, offset: a.width + 4 });
  }, []);

  return (
    <div
      ref={ref}
      data-keeps-selection
      role="menu"
      style={{
        position: 'absolute',
        top: pos?.top ?? 0,
        ...(pos?.side === 'left' ? { right: pos.offset } : { left: pos?.offset ?? 0 }),
      }}
      className={
        'z-50 min-w-[190px] ' +
        panelClass +
        // ponte invisível sobre o vão de 4px: sem ela, o ponteiro sairia do
        // menu ao atravessar o espaço e o submenu fecharia antes de chegar
        (pos?.side === 'left'
          ? " before:absolute before:inset-y-0 before:-right-1 before:w-1 before:content-['']"
          : " before:absolute before:inset-y-0 before:-left-1 before:w-1 before:content-['']")
      }
    >
      <MenuItems items={items} onClose={onClose} />
    </div>
  );
}

/**
 * Menu flutuante. O `data-keeps-selection` mantém a seleção da lista viva ao
 * clicar nos itens (o menu abre num portal, fora da linha do torrent).
 */
export function ContextMenu({
  x,
  y,
  items,
  onClose,
}: {
  x: number;
  y: number;
  items: MenuItem[];
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ x, y });
  // O `onClose` muda a cada render do pai. Guardar numa ref mantém os
  // listeners registrados uma vez só: se o efeito se reinscrevesse no meio do
  // `pointerdown` (porque limpar a seleção re-renderizou), o listener que
  // fecha o menu não chegaria a rodar e ele ficaria aberto.
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const nx = Math.max(6, Math.min(x, window.innerWidth - r.width - 6));
    const ny = Math.max(6, Math.min(y, window.innerHeight - r.height - 6));
    setPos({ x: nx, y: ny });
  }, [x, y]);

  useEffect(() => {
    const close = () => closeRef.current();
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && closeRef.current();
    const onDown = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) closeRef.current();
    };
    window.addEventListener('blur', close);
    window.addEventListener('resize', close);
    window.addEventListener('pointerdown', onDown, true);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('blur', close);
      window.removeEventListener('resize', close);
      window.removeEventListener('pointerdown', onDown, true);
      window.removeEventListener('keydown', onKey);
    };
  }, []);

  return (
    <div
      ref={ref}
      data-keeps-selection
      role="menu"
      style={{ left: pos.x, top: pos.y }}
      className={'fixed z-50 min-w-[210px] ' + panelClass}
      onContextMenu={(e) => e.preventDefault()}
    >
      <MenuItems items={items} onClose={onClose} />
    </div>
  );
}
