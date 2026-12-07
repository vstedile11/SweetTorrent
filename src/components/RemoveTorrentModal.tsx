import { useEffect, useState } from 'react';
import { Check, Trash2, X } from 'lucide-react';
import { useAppStore } from '../store/appStore';
import { formatBytes } from '../lib/format';

/**
 * Confirmação de remoção — substitui o diálogo nativo e decide se os
 * arquivos do disco acompanham o torrent (engine.remove aceita deleteFiles).
 */
export function RemoveTorrentModal() {
  const id = useAppStore((s) => s.removeDialog);
  const torrent = useAppStore((s) => (id ? s.torrents.find((t) => t.infoHash === id) : undefined));
  const close = useAppStore((s) => s.closeRemoveDialog);
  const removeTorrent = useAppStore((s) => s.removeTorrent);
  const [deleteFiles, setDeleteFiles] = useState(false);

  // reabrir para outro torrent reseta a escolha
  useEffect(() => setDeleteFiles(false), [id]);

  useEffect(() => {
    if (!id) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [id, close]);

  if (!id || !torrent) return null;

  const confirm = () => {
    void removeTorrent(torrent.infoHash, deleteFiles);
    close();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-6">
      <div className="absolute inset-0 bg-black/60 backdrop-blur-[2px]" onClick={close} />
      <div className="panel fade-slide-in relative z-10 w-full max-w-[430px] overflow-hidden shadow-modal">
        <div className="flex items-center justify-between border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2.5">
            <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-coral/15 text-coral">
              <Trash2 size={15} />
            </div>
            <h2 className="text-[15px] font-semibold tracking-tight text-white">Remover</h2>
          </div>
          <button className="btn-icon" onClick={close} aria-label="Fechar">
            <X size={15} />
          </button>
        </div>

        <div className="px-5 py-4">
          <p className="text-[13px] leading-relaxed text-[#dfe4ea]">
            Remover <span className="font-semibold text-white">“{torrent.name}”</span> da lista?
          </p>

          <button
            role="checkbox"
            aria-checked={deleteFiles}
            onClick={() => setDeleteFiles((v) => !v)}
            className={
              'mt-4 flex w-full items-start gap-3 rounded-field border px-3.5 py-3 text-left transition-colors ' +
              (deleteFiles ? 'border-coral/40 bg-coral/[0.07]' : 'border-line bg-panel-2 hover:border-white/15')
            }
          >
            <span
              className={
                'mt-[1px] flex h-[17px] w-[17px] shrink-0 items-center justify-center rounded-[5px] border transition-colors ' +
                (deleteFiles ? 'border-coral bg-coral text-[#1c0f10]' : 'border-[#3a4250] bg-transparent text-transparent')
              }
            >
              <Check size={12} strokeWidth={3} />
            </span>
            <span className="min-w-0">
              <span className="block text-[12.5px] font-medium text-white">Apagar também os arquivos do disco</span>
            </span>
          </button>

          {deleteFiles && (
            <p className="mt-2.5 text-[11.5px] leading-relaxed text-[#f5a3a3]">
              Os {formatBytes(torrent.downloaded)} já baixados serão apagados permanentemente — não há como desfazer.
            </p>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-line px-5 py-3.5">
          <button
            onClick={close}
            className="rounded-[10px] px-4 py-2 text-[12.5px] font-medium text-[var(--text-muted)] transition-colors hover:bg-panel-2 hover:text-white"
          >
            Cancelar
          </button>
          <button
            onClick={confirm}
            className={
              'flex items-center gap-2 rounded-[10px] px-4 py-2 text-[12.5px] font-semibold transition-all ' +
              (deleteFiles
                ? 'bg-coral text-[#1c0f10] hover:brightness-110'
                : 'bg-panel-3 text-white ring-1 ring-line hover:bg-[#2c333f]')
            }
          >
            <Trash2 size={13} />
            {deleteFiles ? 'Remover e apagar' : 'Remover'}
          </button>
        </div>
      </div>
    </div>
  );
}
