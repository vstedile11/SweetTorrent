import { FileUp } from 'lucide-react';
import { useAppStore } from '../store/appStore';
import { useT } from '../i18n/useT';

/**
 * Véu de arrastar-e-soltar: roxo suave da marca, desfocado, sobre a janela
 * inteira — com o modal de adicionar aberto ou sem ele. O drop é do WebView,
 * não do DOM, então o véu é só feedback e não captura o mouse.
 */
export function DropOverlay() {
  const t = useT();
  const dropPaths = useAppStore((s) => s.dropPaths);

  if (!dropPaths) return null;

  return (
    <div className="drop-veil fixed inset-0 z-[80] flex items-center justify-center" aria-live="polite">
      <span className="pointer-events-none absolute inset-4 rounded-[20px] border-2 border-dashed border-accent/35" />
      <div className="flex flex-col items-center gap-3.5 px-10 py-8">
        <span className="flex h-12 w-12 items-center justify-center rounded-2xl bg-accent/15 text-accent shadow-[inset_0_0_0_1px_var(--hairline)]">
          <FileUp size={22} />
        </span>
        <p className="text-[17px] font-semibold tracking-tight text-paper">{t.dropFileHere}</p>
      </div>
    </div>
  );
}
