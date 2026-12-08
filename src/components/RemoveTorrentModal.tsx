import { useEffect, useState } from 'react';
import { Check, Trash2, X } from 'lucide-react';
import { useAppStore } from '../store/appStore';
import { formatBytes } from '../lib/format';
import { useT } from '../i18n/useT';

/**
 * Confirmação de remoção — substitui o diálogo nativo e decide se os
 * arquivos do disco acompanham o torrent (engine.remove aceita deleteFiles).
 */
export function RemoveTorrentModal() {
  const t = useT();
  const id = useAppStore((s) => s.removeDialog);
  const many = useAppStore((s) => s.removeManyOpen);
  const selectedIds = useAppStore((s) => s.selection.ids);
  const torrents = useAppStore((s) => s.torrents);
  const torrent = useAppStore((s) => (id ? s.torrents.find((t) => t.infoHash === id) : undefined));
  const close = useAppStore((s) => s.closeRemoveDialog);
  const removeTorrent = useAppStore((s) => s.removeTorrent);
  const removeSelected = useAppStore((s) => s.removeSelected);
  const [deleteFiles, setDeleteFiles] = useState(false);
  const open = Boolean(id) || many;

  // reabrir para outro torrent reseta a escolha
  useEffect(() => setDeleteFiles(false), [id, many]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, close]);

  if (!open) return null;

  const name = torrent?.name ?? '';
  const size = formatBytes(torrent?.size ?? 0);
  const count = many ? selectedIds.length : 0;
  const manySize = many
    ? formatBytes(
        selectedIds.reduce(
          (total, hash) => total + (torrents.find((t) => t.infoHash === hash)?.size ?? 0),
          0,
        ),
      )
    : size;

  const confirm = () => {
    if (many) void removeSelected(selectedIds, deleteFiles);
    else if (id) void removeTorrent(id, deleteFiles);
    close();
  };

  return (
    <div data-keeps-selection className="fixed inset-0 z-50 flex items-center justify-center p-6">
      <div className="absolute inset-0 bg-black/60 backdrop-blur-[2px]" onClick={close} />
      <div className="panel fade-slide-in relative z-10 w-[480px] max-w-[92vw] p-5 shadow-modal">
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-center gap-2.5">
            <div className="flex h-8 w-8 items-center justify-center rounded-[10px] bg-coral/15 text-coral">
              <Trash2 size={15} />
            </div>
            <h2 className="text-[14px] font-semibold tracking-tight text-white">
              {many ? t.removeManyTitle : t.removeTitle}
            </h2>
          </div>
          <button className="btn-icon -mr-1 -mt-1 !h-7 !w-7" onClick={close} aria-label={t.close}>
            <X size={15} />
          </button>
        </div>

        <p className="mt-4 text-[13px] leading-relaxed text-[#d6dbe2]">
          {many ? t.removeManyConfirm(count) : t.removeConfirm(name)}
        </p>

        <label className="mt-4 flex cursor-pointer items-start gap-2.5">
          <span className="relative mt-0.5 inline-flex h-4 w-4 shrink-0">
            <input
              type="checkbox"
              checked={deleteFiles}
              onChange={(e) => setDeleteFiles(e.target.checked)}
              className="peer h-4 w-4 cursor-pointer appearance-none rounded-[4px] border border-line bg-panel-3 transition-colors checked:border-accent checked:bg-accent focus:outline-none focus:ring-2 focus:ring-accent/35"
            />
            <Check
              size={11}
              strokeWidth={2.8}
              className="pointer-events-none absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 text-[#0b0d11] opacity-0 transition-opacity peer-checked:opacity-100"
            />
          </span>
          <span className="text-[12.5px] text-[var(--text-muted)]">
            {many ? t.removeManyFiles : t.alsoDeleteFiles}
          </span>
        </label>

        {deleteFiles && (
          <p className="mt-3 rounded-lg border border-coral/20 bg-coral/[0.07] px-3 py-2 text-[11.5px] leading-relaxed text-coral/90">
            {t.deleteFilesWarning(many ? manySize : size)}
          </p>
        )}

        <div className="mt-5 flex items-center justify-end gap-2">
          <button className="btn-ghost" onClick={close}>
            {t.cancel}
          </button>
          <button className={deleteFiles ? 'btn-danger' : 'btn-primary'} onClick={confirm}>
            {deleteFiles ? t.removeAndDelete : t.remove}
          </button>
        </div>
      </div>
    </div>
  );
}
