import { useCallback, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Check, ChevronDown } from 'lucide-react';

/*
 * Select customizado: o <select> nativo herda o chrome claro do WebView2 e não
 * combina com o app. Este renderiza a lista num portal (fixed), então nada de
 * overflow de modal o corta; abre para cima quando falta espaço embaixo.
 */
export interface SelectOption {
  value: string;
  label: string;
}

const ITEM_H = 31; // py-[7px] + linha de 12px
const MENU_PAD = 8; // p-1 em cima e embaixo
const MENU_MAX = 260;

interface Pos {
  top: number;
  left: number;
  width: number;
  flip: boolean;
}

export function Select({
  value,
  options,
  onChange,
  className = '',
  ariaLabel,
}: {
  value: string;
  options: SelectOption[];
  onChange: (value: string) => void;
  className?: string;
  ariaLabel?: string;
}) {
  const current = options.find((o) => o.value === value);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<Pos | null>(null);
  const [active, setActive] = useState(0);
  const btnRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const place = useCallback(() => {
    const r = btnRef.current?.getBoundingClientRect();
    if (!r) return;
    const h = Math.min(options.length * ITEM_H + MENU_PAD, MENU_MAX);
    const below = window.innerHeight - r.bottom;
    const flip = below < h + 8 && r.top > below;
    setPos({ top: flip ? r.top - h - 4 : r.bottom + 4, left: r.left, width: r.width, flip });
  }, [options.length]);

  const openMenu = useCallback(() => {
    setActive(Math.max(0, options.findIndex((o) => o.value === value)));
    place();
    setOpen(true);
  }, [options, value, place]);

  const pick = useCallback(
    (v: string) => {
      onChange(v);
      setOpen(false);
      btnRef.current?.focus();
    },
    [onChange],
  );

  // fechar com clique fora; reposicionar com resize/scroll enquanto aberto
  useEffect(() => {
    if (!open) return;
    const onDown = (event: PointerEvent) => {
      const node = event.target as Node;
      if (btnRef.current?.contains(node) || menuRef.current?.contains(node)) return;
      setOpen(false);
    };
    const onReflow = () => place();
    window.addEventListener('pointerdown', onDown, true);
    window.addEventListener('resize', onReflow);
    window.addEventListener('scroll', onReflow, true);
    return () => {
      window.removeEventListener('pointerdown', onDown, true);
      window.removeEventListener('resize', onReflow);
      window.removeEventListener('scroll', onReflow, true);
    };
  }, [open, place]);

  const onKeyDown = (event: React.KeyboardEvent<HTMLButtonElement>) => {
    if (!open) {
      if (event.key === 'ArrowDown' || event.key === 'Enter' || event.key === ' ') {
        event.preventDefault();
        openMenu();
      }
      return;
    }
    switch (event.key) {
      case 'Escape':
      case 'Tab':
        setOpen(false);
        break;
      case 'ArrowDown':
        event.preventDefault();
        setActive((a) => (a + 1) % options.length);
        break;
      case 'ArrowUp':
        event.preventDefault();
        setActive((a) => (a - 1 + options.length) % options.length);
        break;
      case 'Home':
        event.preventDefault();
        setActive(0);
        break;
      case 'End':
        event.preventDefault();
        setActive(options.length - 1);
        break;
      case 'Enter':
      case ' ': {
        event.preventDefault();
        const option = options[active];
        if (option) pick(option.value);
        break;
      }
    }
  };

  return (
    <>
      <button
        ref={btnRef}
        type='button'
        role='combobox'
        aria-expanded={open}
        aria-haspopup='listbox'
        aria-label={ariaLabel}
        className={`input flex items-center justify-between gap-2 text-left ${
          open ? 'border-[color-mix(in_srgb,var(--accent)_55%,transparent)]' : ''
        } ${className}`}
        onClick={() => (open ? setOpen(false) : openMenu())}
        onKeyDown={onKeyDown}
      >
        <span className='min-w-0 truncate'>{current?.label ?? '\u00a0'}</span>
        <ChevronDown
          size={13}
          className={`shrink-0 text-[var(--text-faint)] transition-transform duration-150 ${open ? 'rotate-180' : ''}`}
        />
      </button>

      {open && pos
        ? createPortal(
            <div
              ref={menuRef}
              role='listbox'
              className='select-menu fixed z-[90] overflow-y-auto rounded-field border border-line bg-panel-2 p-1 shadow-modal'
              style={{
                top: pos.top,
                left: pos.left,
                width: pos.width,
                maxHeight: MENU_MAX,
                transformOrigin: pos.flip ? 'bottom left' : 'top left',
              }}
            >
              {options.map((option, index) => (
                <button
                  key={option.value}
                  type='button'
                  role='option'
                  aria-selected={option.value === value}
                  className={`flex w-full items-center justify-between gap-2 rounded-[7px] px-2.5 py-[7px] text-left text-[12px] transition-colors ${
                    index === active ? 'bg-panel-3 text-paper' : 'text-[var(--text-muted)]'
                  }`}
                  onPointerEnter={() => setActive(index)}
                  onClick={() => pick(option.value)}
                >
                  <span className='min-w-0 truncate'>{option.label}</span>
                  {option.value === value ? <Check size={13} className='shrink-0 text-accent' /> : null}
                </button>
              ))}
            </div>,
            document.body,
          )
        : null}
    </>
  );
}
