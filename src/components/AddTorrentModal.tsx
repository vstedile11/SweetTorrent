import { useEffect, useMemo, useState } from 'react';
import {
  Link2,
  X,
  FolderOpen,
  Magnet,
  FileUp,
  Loader2,
  ChevronRight,
  ChevronDown,
  File as FileIcon,
  Folder as FolderIcon,
  Check,
  Minus,
  Search,
  ArrowLeft,
} from 'lucide-react';
import { useAppStore } from '../store/appStore';
import { engineApi } from '../lib/engine';
import { formatBytes, shortHash } from '../lib/format';
import type { PreviewFile, TorrentPreview } from '../lib/types';

type Tab = 'magnet' | 'file';

/* ── árvore de arquivos ─────────────────────────────────────────────────── */

interface Node {
  name: string;
  path: string;
  file?: PreviewFile;
  children: Node[];
  totalSize: number;
  leafIndices: number[];
}

function buildTree(files: PreviewFile[]): Node[] {
  const root: Node = { name: '', path: '', children: [], totalSize: 0, leafIndices: [] };
  for (const f of files) {
    const parts = f.path.split(/[\\/]+/).filter(Boolean);
    let node = root;
    let acc = '';
    parts.forEach((part, i) => {
      acc += (acc ? '/' : '') + part;
      if (i === parts.length - 1) {
        node.children.push({ name: part, path: acc, file: f, children: [], totalSize: f.size, leafIndices: [f.index] });
      } else {
        let child = node.children.find((c) => !c.file && c.path === acc);
        if (!child) {
          child = { name: part, path: acc, children: [], totalSize: 0, leafIndices: [] };
          node.children.push(child);
        }
        node = child;
      }
    }
    );
  }
  const finalize = (n: Node): void => {
    if (!n.file) {
      n.children.forEach(finalize);
      n.totalSize = n.children.reduce((acc, c) => acc + c.totalSize, 0);
      n.leafIndices = n.children.flatMap((c) => c.leafIndices);
    }
  };
  root.children.forEach(finalize);
  const sort = (n: Node): void => {
    n.children.sort((a, b) => {
      const af = a.file ? 1 : 0;
      const bf = b.file ? 1 : 0;
      return af - bf || a.name.localeCompare(b.name);
    });
    n.children.forEach(sort);
  };
  sort(root);
  return root.children;
}

function CheckBox({ state }: { state: 'on' | 'off' | 'some' }) {
  return (
    <span
      className={
        'flex h-[14px] w-[14px] shrink-0 items-center justify-center rounded-[4px] border transition-colors ' +
        (state === 'on'
          ? 'border-accent bg-accent text-white'
          : state === 'some'
            ? 'border-accent/70 bg-accent/15 text-accent'
            : 'border-[#3a414c] bg-panel-3 text-transparent')
      }
    >
      {state === 'on' ? <Check size={11} strokeWidth={3} /> : state === 'some' ? <Minus size={10} strokeWidth={3} /> : null}
    </span>
  );
}

/* ── modal ──────────────────────────────────────────────────────────────── */

export function AddTorrentModal() {
  const open = useAppStore((s) => s.addModalOpen);
  const close = useAppStore((s) => s.closeAddModal);
  const previewTorrent = useAppStore((s) => s.previewTorrent);
  const addTorrentSelected = useAppStore((s) => s.addTorrentSelected);
  const chooseTorrentFile = useAppStore((s) => s.chooseTorrentFile);
  const settings = useAppStore((s) => s.settings);
  const busy = useAppStore((s) => s.busy);
  const pendingSource = useAppStore((s) => s.pendingSource);

  const [step, setStep] = useState<'input' | 'config'>('input');
  const [tab, setTab] = useState<Tab>('magnet');
  const [magnet, setMagnet] = useState('');
  const [filePath, setFilePath] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [previewing, setPreviewing] = useState(false);

  // etapa de configuração
  const [preview, setPreview] = useState<TorrentPreview | null>(null);
  const [source, setSource] = useState<{ kind: Tab; value: string }>({ kind: 'magnet', value: '' });
  const [folder, setFolder] = useState('');
  const [subfolder, setSubfolder] = useState(true);
  const [start, setStart] = useState(true);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState('');

  useEffect(() => {
    if (!open) return;
    setStep('input');
    setError(null);
    setPreviewing(false);
    setPreview(null);
    setFilter('');
    setCollapsed(new Set());
    // Fonte entregue pelo SO (magnet ou .torrent) entra já preenchida.
    if (pendingSource) {
      setTab(pendingSource.kind);
      setMagnet(pendingSource.kind === 'magnet' ? pendingSource.value : '');
      setFilePath(pendingSource.kind === 'file' ? pendingSource.value : '');
    } else {
      setTab('magnet');
      setMagnet('');
      setFilePath('');
    }
  }, [open, pendingSource]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || busy) return;
      if (step === 'config') setStep('input');
      else close();
    };
    if (open) window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, close, busy, step]);

  const tree = useMemo(() => (preview ? buildTree(preview.files) : []), [preview]);

  // raiz estilo qBittorrent: só existe quando a subpasta será criada de fato.
  // Sem subpasta, a árvore crua espelha o que vai cair na pasta escolhida.
  const displayRoots = useMemo<Node[]>(() => {
    if (!preview) return [];
    if (!subfolder || !preview.isFolder) return tree;
    let children = tree;
    if (children.length === 1 && !children[0].file && children[0].name === preview.name) {
      children = children[0].children;
    }
    return [
      {
        name: preview.name,
        path: '\u0000root',
        children,
        totalSize: preview.totalSize,
        leafIndices: preview.files.map((f) => f.index),
      },
    ];
  }, [preview, tree, subfolder]);

  const q = filter.trim().toLowerCase();
  const matches = (n: Node): boolean => {
    if (n.file) return n.file.path.toLowerCase().includes(q);
    if (n.name.toLowerCase().includes(q)) return true;
    return n.children.some(matches);
  };

  if (!open) return null;

  const selCount = (n: Node) => n.leafIndices.reduce((acc, i) => acc + (selected.has(i) ? 1 : 0), 0);
  const nodeState = (n: Node): 'on' | 'off' | 'some' => {
    const c = selCount(n);
    return c === 0 ? 'off' : c === n.leafIndices.length ? 'on' : 'some';
  };
  const toggleNode = (n: Node) => {
    setSelected((current) => {
      const next = new Set(current);
      const on = nodeState(n) === 'on';
      for (const i of n.leafIndices) {
        if (on) next.delete(i);
        else next.add(i);
      }
      return next;
    });
  };
  const toggleFolderOpen = (path: string) => {
    setCollapsed((current) => {
      const next = new Set(current);
      if (!next.delete(path)) next.add(path);
      return next;
    });
  };

  const selectedSize = preview ? preview.files.reduce((acc, f) => acc + (selected.has(f.index) ? f.size : 0), 0) : 0;

  const handleContinue = async () => {
    setError(null);
    const kind: Tab = tab;
    const value = tab === 'magnet' ? magnet.trim() : filePath;
    if (!value) {
      setError(tab === 'magnet' ? 'Cole um link magnet.' : 'Escolha um arquivo .torrent.');
      return;
    }
    setPreviewing(true);
    const result = await previewTorrent(kind, value);
    setPreviewing(false);
    if (!result.ok || !result.preview) {
      setError(result.error ?? 'Não foi possível ler os metadados.');
      return;
    }
    setPreview(result.preview);
    setSource({ kind, value });
    setFolder(settings.downloadDir || '');
    setSubfolder(result.preview.isFolder);
    setStart(true);
    setFilter('');
    setSelected(new Set(result.preview.files.map((f) => f.index)));
    // pastas começam minimizadas (a raiz sintética \u0000root fica aberta)
    const cols = new Set<string>();
    const walk = (nodes: Node[]): void => {
      for (const n of nodes) {
        if (!n.file) {
          cols.add(n.path);
          walk(n.children);
        }
      }
    };
    walk(buildTree(result.preview.files));
    setCollapsed(cols);
    setStep('config');
  };

  const handleAdd = async () => {
    if (!preview) return;
    setError(null);
    const all = selected.size === preview.files.length;
    // subpasta = concatenar aqui, pois output_folder explícito desliga a subpasta automática do motor
    let out = folder.trim();
    if (subfolder && preview.isFolder && out) {
      const sep = out.includes('\\') ? '\\' : '/';
      out = out.replace(/[\\/]+$/, '') + sep + preview.name;
    }
    const result = await addTorrentSelected(
      source.kind,
      source.value,
      out,
      all ? null : [...selected],
      start,
    );
    if (!result.ok) setError(result.error ?? 'Não foi possível adicionar.');
  };

  const chooseFile = async () => {
    const path = await chooseTorrentFile();
    if (path) {
      setFilePath(path);
      setError(null);
    }
  };

  const pickFolder = async () => {
    const dir = await engineApi.pickDirectory();
    if (typeof dir === 'string' && dir) setFolder(dir);
  };

  const renderNode = (n: Node, depth: number): React.ReactNode => {
    if (q && !matches(n)) return null;
    const key = n.path;
    if (n.file) {
      const on = selected.has(n.file.index);
      return (
        <button
          key={key}
          onClick={() => toggleNode(n)}
          className="flex w-full items-center gap-2 rounded-md py-[7px] pr-8 text-left transition-colors hover:bg-panel-2"
          style={{ paddingLeft: 10 + depth * 18 }}
        >
          <span className="w-4 shrink-0" />{/* slot da seta: alinha com pastas */}
          <span onClick={(e) => { e.stopPropagation(); toggleNode(n); }} className="flex">
            <CheckBox state={on ? 'on' : 'off'} />
          </span>
          <span className="flex w-[14px] shrink-0 justify-center">
            <FileIcon size={13} className="text-[var(--text-faint)]" />
          </span>
          <span className="min-w-0 flex-1 truncate text-[12px] text-[#dfe4ea]">{n.name}</span>
          <span className="w-[76px] shrink-0 text-right text-[11px] tabular-nums text-[var(--text-muted)]">
            {formatBytes(n.file.size)}
          </span>
        </button>
      );
    }
    const isOpen = !collapsed.has(n.path);
    const state = nodeState(n);
    return (
      <div key={key}>
        <div
          className="flex w-full cursor-pointer items-center gap-2 rounded-md py-[7px] pr-8 text-left transition-colors hover:bg-panel-2"
          style={{ paddingLeft: 10 + depth * 18 }}
          onClick={() => toggleNode(n)}
        >
          <span
            className="flex w-4 shrink-0 items-center justify-center text-[var(--text-faint)]"
            onClick={(e) => {
              e.stopPropagation();
              toggleFolderOpen(n.path);
            }}
          >
            {isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
          </span>
          <span onClick={(e) => { e.stopPropagation(); toggleNode(n); }} className="flex">
            <CheckBox state={state} />
          </span>
          <FolderIcon size={14} className="shrink-0 text-accent/70" />
          <span className={'min-w-0 flex-1 truncate text-[12px] text-[#dfe4ea] ' + (depth === 0 && n.path === '\u0000root' ? 'font-semibold text-white' : '')}>
            {n.name}
          </span>
          <span className="w-[76px] shrink-0 text-right text-[11px] tabular-nums text-[var(--text-muted)]">
            {formatBytes(n.totalSize)}
          </span>
        </div>
        {isOpen && n.children.map((c) => renderNode(c, depth + 1))}
      </div>
    );
  };

  /* ── passo 1: origem ── */

  if (step === 'input') {
    return (
      <div className="fixed inset-0 z-50 flex items-center justify-center p-6">
        <div className="absolute inset-0 bg-black/60 backdrop-blur-[2px]" onClick={() => !busy && close()} />
        <div className="panel fade-slide-in relative z-10 w-full max-w-[560px] overflow-hidden shadow-modal">
          <div className="flex items-center justify-between border-b border-line px-5 py-3.5">
            <div className="flex items-center gap-2.5">
              <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-accent/15 text-accent">
                <Link2 size={15} />
              </div>
              <h2 className="text-[15px] font-semibold tracking-tight text-white">Adicionar torrent</h2>
            </div>
            <button className="btn-icon" onClick={close} aria-label="Fechar" disabled={busy || previewing}>
              <X size={15} />
            </button>
          </div>

          <div className="px-5 py-4">
            <div className="mb-4 flex gap-1 rounded-[10px] bg-panel-2 p-1">
              <button
                onClick={() => {
                  setTab('magnet');
                  setError(null);
                }}
                className={
                  'flex flex-1 items-center justify-center gap-2 rounded-md px-3 py-1.5 text-[12.5px] font-medium transition-colors ' +
                  (tab === 'magnet'
                    ? 'bg-panel-3 text-white ring-1 ring-line'
                    : 'text-[var(--text-faint)] hover:text-[#dfe4ea]')
                }
              >
                <Magnet size={13} />
                Link magnet
              </button>
              <button
                onClick={() => {
                  setTab('file');
                  setError(null);
                }}
                className={
                  'flex flex-1 items-center justify-center gap-2 rounded-md px-3 py-1.5 text-[12.5px] font-medium transition-colors ' +
                  (tab === 'file'
                    ? 'bg-panel-3 text-white ring-1 ring-line'
                    : 'text-[var(--text-faint)] hover:text-[#dfe4ea]')
                }
              >
                <FileUp size={13} />
                Arquivo .torrent
              </button>
            </div>

            {tab === 'magnet' ? (
              <>
                <label className="mb-1.5 block text-[12px] font-medium text-[var(--text-muted)]">Link magnet</label>
                <textarea
                  value={magnet}
                  onChange={(e) => {
                    setMagnet(e.target.value);
                    setError(null);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !busy && !previewing) void handleContinue();
                  }}
                  placeholder="magnet:?xt=urn:btih:..."
                  rows={3}
                  className="input w-full resize-none px-3 py-2.5 leading-relaxed"
                  autoFocus
                  spellCheck={false}
                  disabled={busy || previewing}
                />
                <p className="mt-1.5 text-[11px] text-[var(--text-faint)]">
                  Nome, tamanho e arquivos são lidos antes de adicionar. Links que não são magnet não são aceitos.
                </p>
              </>
            ) : (
              <>
                <label className="mb-1.5 block text-[12px] font-medium text-[var(--text-muted)]">
                  Arquivo .torrent
                </label>
                <button
                  onClick={() => void chooseFile()}
                  disabled={busy || previewing}
                  className="flex w-full items-center gap-3 rounded-field border border-dashed border-line bg-panel-2 px-3.5 py-3 text-left transition-colors hover:border-accent/40 hover:bg-panel-3 disabled:opacity-60"
                >
                  <FileUp size={18} className="shrink-0 text-[var(--text-faint)]" />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-[12.5px] text-[#dfe4ea]">
                      {filePath ? filePath.split(/[\\/]/).pop() : 'Escolher arquivo .torrent'}
                    </span>
                    <span className="block truncate text-[10.5px] text-[var(--text-faint)]">
                      {filePath || 'Nenhum arquivo selecionado'}
                    </span>
                  </span>
                </button>
                <p className="mt-1.5 text-[11px] text-[var(--text-faint)]">
                  O arquivo é lido pelo motor local — nada é enviado para a internet.
                </p>
              </>
            )}

            {error && (
              <div className="mt-3 rounded-lg border border-coral/25 bg-coral/10 px-3 py-2 text-[12px] text-coral">
                {error}
              </div>
            )}
          </div>

          <div className="flex items-center justify-end gap-2 border-t border-line px-5 py-3">
            <p className="mr-auto text-[11px] text-[var(--text-faint)]">
              {previewing ? (
                <span className="flex items-center gap-1.5">
                  <Loader2 size={11} className="animate-spin" />
                  Lendo metadados do torrent…
                </span>
              ) : (
                <>
                  <span className="kbd-hint">Ctrl+Enter</span> para continuar
                </>
              )}
            </p>
            <button className="btn-ghost" onClick={close} disabled={busy || previewing}>
              Cancelar
            </button>
            <button className="btn-primary" onClick={() => void handleContinue()} disabled={busy || previewing}>
              {previewing ? <Loader2 size={13} className="animate-spin" /> : <Link2 size={13} />}
              Continuar
            </button>
          </div>
        </div>
      </div>
    );
  }

  /* ── passo 2: configurar destino e arquivos ── */

  if (!preview) return null;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-6">
      <div className="absolute inset-0 bg-black/60 backdrop-blur-[2px]" onClick={() => !busy && close()} />
      <div className="panel fade-slide-in relative z-10 flex h-[560px] w-[900px] max-w-full flex-col overflow-hidden shadow-modal">
        <div className="flex items-center justify-between border-b border-line px-5 py-3.5">
          <div className="flex min-w-0 items-center gap-2.5">
            <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-accent/15 text-accent">
              <Link2 size={15} />
            </div>
            <h2 className="min-w-0 truncate text-[15px] font-semibold tracking-tight text-white">{preview.name}</h2>
          </div>
          <button className="btn-icon shrink-0" onClick={close} aria-label="Fechar" disabled={busy}>
            <X size={15} />
          </button>
        </div>

        <div className="flex min-h-0 flex-1">
          {/* coluna esquerda */}
          <div className="flex w-[320px] shrink-0 flex-col gap-5 overflow-auto border-r border-line p-5">
            <div>
              <label className="mb-1.5 block text-[12px] font-medium text-[var(--text-muted)]">Salvar em</label>
              <div className="flex items-center gap-1.5">
                <input
                  type="text"
                  value={folder}
                  onChange={(e) => setFolder(e.target.value)}
                  placeholder="Pasta de download"
                  className="input h-8 min-w-0 flex-1 px-2.5 text-[12px]"
                  disabled={busy}
                />
                <button className="btn-ghost !px-2 !py-1.5" onClick={() => void pickFolder()} data-tip="Escolher pasta" aria-label="Escolher pasta" disabled={busy}>
                  <FolderOpen size={13} />
                </button>
              </div>
            </div>

            <label className="flex cursor-pointer items-center gap-2.5 text-[12.5px] text-[#dfe4ea]">
              <input
                type="checkbox"
                checked={subfolder}
                onChange={(e) => setSubfolder(e.target.checked)}
                disabled={!preview.isFolder || busy}
                className="peer sr-only"
              />
              <span className="flex h-[15px] w-[15px] items-center justify-center rounded-[4px] border border-[#3a414c] bg-panel-3 text-transparent transition-colors peer-checked:border-accent peer-checked:bg-accent peer-checked:text-white peer-disabled:opacity-40">
                <Check size={11} strokeWidth={3} />
              </span>
              Criar subpasta
            </label>

            <label className="flex cursor-pointer items-center gap-2.5 text-[12.5px] text-[#dfe4ea]">
              <input
                type="checkbox"
                checked={start}
                onChange={(e) => setStart(e.target.checked)}
                className="peer sr-only"
              />
              <span className="flex h-[15px] w-[15px] items-center justify-center rounded-[4px] border border-[#3a414c] bg-panel-3 text-transparent transition-colors peer-checked:border-accent peer-checked:bg-accent peer-checked:text-white">
                <Check size={11} strokeWidth={3} />
              </span>
              Iniciar torrent
            </label>

            <div className="mt-auto rounded-field border border-line bg-panel-2/60 p-3.5">
              <p className="mb-2 text-[10px] font-semibold uppercase tracking-wider text-[var(--text-faint)]">
                Informações do torrent
              </p>
              <dl className="space-y-1.5 text-[11.5px]">
                <div className="flex justify-between gap-3">
                  <dt className="text-[var(--text-faint)]">Tamanho</dt>
                  <dd className="tabular-nums text-[#dfe4ea]">{formatBytes(preview.totalSize)}</dd>
                </div>
                <div className="flex justify-between gap-3">
                  <dt className="text-[var(--text-faint)]">Selecionado</dt>
                  <dd className="tabular-nums text-accent">{formatBytes(selectedSize)}</dd>
                </div>
                <div className="flex justify-between gap-3">
                  <dt className="text-[var(--text-faint)]">Arquivos</dt>
                  <dd className="tabular-nums text-[#dfe4ea]">{preview.files.length}</dd>
                </div>
                <div className="flex justify-between gap-3">
                  <dt className="text-[var(--text-faint)]">Hash v1</dt>
                  <dd className="truncate font-mono text-[10.5px] text-[var(--text-muted)]" data-tip={preview.infoHash}>
                    {shortHash(preview.infoHash, 12)}
                  </dd>
                </div>
              </dl>
            </div>
          </div>

          {/* coluna direita: árvore de arquivos */}
          <div className="flex min-w-0 flex-1 flex-col">
            <div className="flex items-center gap-2 border-b border-line px-4 py-2.5">
              <button
                className="rounded-md border border-line bg-panel-3 px-2.5 py-1 text-[11.5px] font-medium text-[#dfe4ea] transition-colors hover:border-accent/45 hover:bg-panel-2 hover:text-white"
                onClick={() => preview && setSelected(new Set(preview.files.map((f) => f.index)))}
              >
                Selecionar tudo
              </button>
              <button
                className="rounded-md border border-line bg-panel-3 px-2.5 py-1 text-[11.5px] font-medium text-[#dfe4ea] transition-colors hover:border-accent/45 hover:bg-panel-2 hover:text-white"
                onClick={() => setSelected(new Set())}
              >
                Nenhum
              </button>
              <div className="relative ml-auto w-[180px]">
                <Search size={12} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-[var(--text-faint)]" />
                <input
                  type="text"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                  placeholder="Filtrar arquivos..."
                  className="input h-7 w-full pl-7 pr-2 text-[11.5px]"
                />
              </div>
            </div>
            <div className="flex items-center border-b border-line bg-panel-2/80 pl-3 pr-8 py-2 text-[11.5px] font-semibold text-[#dfe4ea]">
              <span className="min-w-0 flex-1">Nome</span>
              <span className="w-[80px] shrink-0 text-right">Tamanho</span>
            </div>
            <div className="min-h-0 flex-1 overflow-auto py-1.5">{displayRoots.map((n) => renderNode(n, 0))}</div>
            {error && (
              <div className="border-t border-line px-4 py-2 text-[12px] text-coral">{error}</div>
            )}
          </div>
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-line px-5 py-3">
          <button className="btn-ghost" onClick={() => setStep('input')} disabled={busy}>
            <ArrowLeft size={13} />
            Voltar
          </button>
          <button className="btn-ghost" onClick={close} disabled={busy}>
            Cancelar
          </button>
          <button
            className="btn-primary"
            onClick={() => void handleAdd()}
            disabled={busy || selected.size === 0}
            data-tip={selected.size === 0 ? 'Selecione ao menos um arquivo' : undefined}
          >
            {busy && <Loader2 size={13} className="animate-spin" />}
            <Link2 size={13} />
            Adicionar
          </button>
        </div>
      </div>
    </div>
  );
}
