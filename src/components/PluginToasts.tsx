import { useEffect, useState } from 'react';
import { Bell, X } from 'lucide-react';
import { useT } from '../i18n/useT';

export interface Toast {
  id: number;
  title: string;
  body: string;
  tone: 'info' | 'error';
}

const AUTO_DISMISS_MS = 6000;

/**
 * Avisos dentro do app — hoje, o destino das notificações de plugin. Não usa
 * notificação nativa de propósito: ela furtaria o foco da janela.
 */
export function PluginToasts({ items, onDismiss }: { items: Toast[]; onDismiss: (id: number) => void }) {
  return (
    <div className='pointer-events-none fixed bottom-4 left-1/2 z-[70] flex w-[min(420px,calc(100vw-32px))] -translate-x-1/2 flex-col items-stretch gap-2'>
      {items.map((toast) => (
        <ToastCard key={toast.id} toast={toast} onDismiss={onDismiss} />
      ))}
    </div>
  );
}

function ToastCard({ toast, onDismiss }: { toast: Toast; onDismiss: (id: number) => void }) {
  const t = useT();
  const [leaving, setLeaving] = useState(false);

  useEffect(() => {
    const timer = setTimeout(() => setLeaving(true), AUTO_DISMISS_MS);
    return () => clearTimeout(timer);
  }, []);

  useEffect(() => {
    if (!leaving) return;
    const timer = setTimeout(() => onDismiss(toast.id), 220);
    return () => clearTimeout(timer);
  }, [leaving, onDismiss, toast.id]);

  const tone = toast.tone === 'error' ? 'text-coral' : 'text-accent';

  return (
    <div
      className='pointer-events-auto panel flex items-start gap-3 px-3.5 py-3 shadow-modal transition-all duration-200'
      style={{ opacity: leaving ? 0 : 1, transform: leaving ? 'translateY(6px)' : 'none' }}
    >
      <span className={'mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-lg bg-panel-2 ' + tone}>
        <Bell size={12} />
      </span>
      <div className='min-w-0 flex-1'>
        <div className='text-[12.5px] font-medium text-paper'>{toast.title}</div>
        {toast.body ? (
          <div className='mt-0.5 whitespace-pre-line text-[11.5px] leading-relaxed text-[var(--text-muted)]'>
            {toast.body}
          </div>
        ) : null}
      </div>
      <button className='btn-icon !p-1' aria-label={t.closeNotice} onClick={() => setLeaving(true)}>
        <X size={12} />
      </button>
    </div>
  );
}