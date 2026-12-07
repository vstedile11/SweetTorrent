import { useEffect, useLayoutEffect, useRef, useState } from 'react';

export interface MenuItem {
  /** Desenha uma linha acima deste item (separa grupos, como plugins). */
  dividerBefore?: boolean;
  label: string;
  icon?: React.ReactNode;
  shortcut?: string;
  danger?: boolean;
  disabled?: boolean;
  onClick?: () => void;
}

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

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const nx = Math.max(6, Math.min(x, window.innerWidth - r.width - 6));
    const ny = Math.max(6, Math.min(y, window.innerHeight - r.height - 6));
    setPos({ x: nx, y: ny });
  }, [x, y]);

  useEffect(() => {
    const close = () => onClose();
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    const onDown = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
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
  }, [onClose]);

  return (
    <div
      ref={ref}
      style={{ left: pos.x, top: pos.y }}
      className="fixed z-50 min-w-[210px] rounded-field border border-white/[0.08] bg-panel-2/95 p-1 shadow-modal backdrop-blur-md"
      onContextMenu={(e) => e.preventDefault()}
    >
      {items.map((item, index) => (
        <div key={index}>
          {item.dividerBefore ? <div className="my-1 h-px bg-white/[0.07]" /> : null}
        <button
          key={index}
          disabled={item.disabled}
          onClick={() => {
            onClose();
            item.onClick?.();
          }}
          className={
            'flex w-full items-center gap-2.5 rounded-[9px] px-2.5 py-[7px] text-left text-[12px] transition-colors ' +
            (item.danger
              ? 'text-coral hover:bg-coral/15'
              : 'text-[#dfe4ea] hover:bg-panel-3') +
            (item.disabled ? ' pointer-events-none opacity-40' : '')
          }
        >
          {item.icon ? <span className="flex w-4 shrink-0 justify-center opacity-80">{item.icon}</span> : <span className="w-4" />}
          <span className="flex-1 truncate">{item.label}</span>
          {item.shortcut ? (
            <span className="shrink-0 text-[10px] text-[var(--text-faint)]">{item.shortcut}</span>
          ) : null}
        </button>
        </div>
      ))}
    </div>
  );
}
