import { useEffect, useState } from 'react';
import {
  X,
  Folder,
  Gauge,
  Network,
  SlidersHorizontal,
  ChevronsDown,
  Globe,
  RotateCcw,
  Loader2,
  ShieldAlert,
} from 'lucide-react';
import { useAppStore, defaultSettings, defaultUi, type UiSettings } from '../store/appStore';
import { useT } from '../i18n/useT';
import { LOCALE_OPTIONS, type Locale } from '../i18n';
import { Select } from './Select';
import type { Settings } from '../lib/types';

type CatId = 'behavior' | 'downloads' | 'connection' | 'speed' | 'bittorrent';

const catIds: { id: CatId; icon: typeof Folder }[] = [
  { id: 'behavior', icon: SlidersHorizontal },
  { id: 'downloads', icon: ChevronsDown },
  { id: 'connection', icon: Network },
  { id: 'speed', icon: Gauge },
  { id: 'bittorrent', icon: Globe },
];

function Group({ children }: { children: React.ReactNode }) {
  return <div className="max-w-[480px] divide-y divide-line/60">{children}</div>;
}

/* rótulo de subcategoria: aparece só onde a subcategoria muda (divide-y já desenha a linha acima) */
function Sub({ children }: { children: React.ReactNode }) {
  return (
    <div className="pb-0.5 pt-4 text-[9.5px] font-semibold uppercase tracking-[0.16em] text-accent/60">
      {children}
    </div>
  );
}

function Row({ label, hint, children }: { label: string; hint?: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-5 py-3.5">
      <div className="min-w-0">
        <div className="text-[12px] font-medium text-[#dfe4ea]">{label}</div>
        {hint && <div className="mt-0.5 text-[10.5px] text-[var(--text-faint)]">{hint}</div>}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  );
}

function Toggle({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className={
        'relative inline-flex h-[22px] w-10 items-center rounded-full border transition-colors ' +
        (checked ? 'border-accent/40 bg-accent/35' : 'border-line bg-panel-3')
      }
    >
      <span
        className={
          'inline-block h-3.5 w-3.5 rounded-full bg-white shadow transition-transform ' +
          (checked ? 'translate-x-[19px]' : 'translate-x-[3px]')
        }
      />
    </button>
  );
}

function NumberInput({
  value,
  onChange,
  min = 0,
  max,
  suffix,
}: {
  value: number;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
  suffix?: string;
}) {
  return (
    <div className="flex items-center gap-2">
      <input
        type="number"
        min={min}
        max={max}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
        className="input h-8 w-24 text-right text-[12px] tabular-nums"
      />
      {suffix && <span className="w-10 text-[10.5px] text-[var(--text-faint)]">{suffix}</span>}
    </div>
  );
}

/** Ratio com duas casas (0 = sem limite), igual ao que o motor guarda. */
export function clampRatio(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 0;
  return Math.min(100, Math.round(value * 100) / 100);
}

export function SettingsModal() {
  const t = useT();
  const open = useAppStore((s) => s.settingsOpen);
  const close = useAppStore((s) => s.closeSettings);
  const settings = useAppStore((s) => s.settings);
  const ui = useAppStore((s) => s.ui);
  const saveUi = useAppStore((s) => s.saveUi);
  const saveSettings = useAppStore((s) => s.saveSettings);
  const pickDownloadDir = useAppStore((s) => s.pickDownloadDir);
  const stats = useAppStore((s) => s.stats);
  const pendingRestart = useAppStore((s) => s.pendingRestart);
  const restartEngine = useAppStore((s) => s.restartEngine);
  const applyLiveSettings = useAppStore((s) => s.applyLiveSettings);

  const [draft, setDraft] = useState<Settings>(settings);
  const [draftUi, setDraftUi] = useState<UiSettings>(ui);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [cat, setCat] = useState<CatId>('behavior');

  useEffect(() => {
    if (open) {
      setDraft(settings);
      setDraftUi(ui);
      setSaving(false);
      setError(null);
    }
    // Os snapshots chegam a cada segundo; só reiniciamos o rascunho ao abrir.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !saving) close();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, close, saving]);

  if (!open) return null;

  const catLabel: Record<CatId, string> = {
    behavior: t.behavior,
    downloads: t.downloads,
    connection: t.connection,
    speed: t.speed,
    bittorrent: t.bittorrent,
  };

  const set = <K extends keyof Settings>(key: K, value: Settings[K]) =>
    setDraft((current) => ({ ...current, [key]: value }));

  const chooseDir = async () => {
    const dir = await pickDownloadDir();
    if (dir) set('downloadDir', dir);
  };

  /* campos que o librqbit só lê ao criar a sessão: precisam de reinício */
  const restartKeys: (keyof Settings)[] = [
    'listenPort',
    'dht',
    'lsd',
    'upnp',
    'ipv6',
    'utp',
    'maxPeersPerTorrent',
    'proxyUrl',
    'blocklistPath',
  ];
  // A fila é aplicada na hora, sem reiniciar.
  const liveKeys: (keyof Settings)[] = ['maxActiveDownloads'];
  const restartNeeded = restartKeys.some((key) => draft[key] !== settings[key]);
  const liveChanged = liveKeys.some((key) => draft[key] !== settings[key]);

  const save = async (restart = restartNeeded) => {
    setError(null);
    if (!draft.downloadDir.trim()) {
      setError(t.chooseDownloadFolderError);
      return;
    }
    setSaving(true);
    saveUi(draftUi);
    const ok = await saveSettings(draft, restart);
    if (ok && liveChanged && !restart) await applyLiveSettings(draft);
    setSaving(false);
    if (!ok) setError(t.saveSettingsError);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-6">
      <div className="absolute inset-0 bg-black/60 backdrop-blur-[2px]" onClick={() => !saving && close()} />
      <div className="panel fade-slide-in relative z-10 flex h-[560px] w-[860px] max-w-[92vw] flex-col overflow-hidden shadow-modal">
        <button
          className="btn-icon absolute right-3 top-3 z-20 !h-7 !w-7"
          onClick={close}
          aria-label={t.close}
          disabled={saving}
        >
          <X size={15} />
        </button>
        <div className="flex min-h-0 flex-1">
          {/* barra lateral de categorias */}
          <nav className="flex w-[172px] shrink-0 flex-col gap-0.5 border-r border-line bg-panel-2/40 p-2">
            <h2 className="px-2.5 pb-2 pt-1 text-[12px] font-semibold tracking-tight text-white">{t.settingsTitle}</h2>
            {catIds.map((c) => {
              const Icon = c.icon;
              const on = c.id === cat;
              const label = catLabel[c.id];
              return (
                <button
                  key={c.id}
                  onClick={() => setCat(c.id)}
                  className={
                    'relative flex items-center gap-2.5 overflow-hidden whitespace-nowrap rounded-[10px] px-2.5 py-2 text-[12.5px] transition-colors duration-150 ' +
                    (on ? 'bg-accent/10 text-white' : 'text-[var(--text-muted)] hover:bg-panel-2 hover:text-[#dfe4ea]')
                  }
                >
                  {on && (
                    <span className="absolute left-0 top-1/2 h-[18px] w-[3px] -translate-y-1/2 rounded-r-full bg-accent" />
                  )}
                  <Icon size={15} className={on ? 'shrink-0 text-accent' : 'shrink-0 text-[var(--text-faint)]'} />
                  <span className="min-w-0 flex-1 truncate text-left font-medium">{label}</span>
                </button>
              );
            })}
          </nav>

          {/* painel da categoria ativa: 1ª linha centralizada com o 1º botão da sidebar (centro ≈55px) */}
          <div key={cat} className="fade-slide-in flex min-w-0 flex-1 flex-col overflow-auto px-7 pb-6 pt-[34px]">
            <div className="w-full space-y-4">
              {cat === 'behavior' && (
                <Group>
                  <Sub>{t.language}</Sub>
                  <Row label={t.language} hint={t.languageHint}>
                    <Select
                      value={draftUi.language}
                      options={LOCALE_OPTIONS}
                      onChange={(v) => setDraftUi((u) => ({ ...u, language: v as Locale }))}
                      className='h-8 w-[180px] text-[12px]'
                      ariaLabel={t.language}
                    />
                  </Row>
                  <Sub>{t.listSection}</Sub>
                  <Row label={t.alternatingRows} hint={t.alternatingRowsHint}>
                    <Toggle
                      checked={draftUi.zebraRows}
                      onChange={(v) => setDraftUi((u) => ({ ...u, zebraRows: v }))}
                    />
                  </Row>
                  <Sub>{t.cloudsSection}</Sub>
                  <Row label={t.clouds} hint={t.cloudsHint}>
                    <Toggle checked={draftUi.clouds} onChange={(v) => setDraftUi((u) => ({ ...u, clouds: v }))} />
                  </Row>
                  <Row label={t.cloudOpacity} hint={t.cloudOpacityHint}>
                    <div
                      className={
                        'flex items-center gap-2.5 ' +
                        (draftUi.clouds ? '' : 'pointer-events-none opacity-40')
                      }
                    >
                      <input
                        type="range"
                        min={0}
                        max={2}
                        step={0.1}
                        value={draftUi.cloudOpacity}
                        onChange={(e) => setDraftUi((u) => ({ ...u, cloudOpacity: Number(e.target.value) }))}
                        className="h-1 w-28 cursor-pointer accent-accent"
                      />
                      <span className="w-8 text-right text-[11px] tabular-nums text-[var(--text-muted)]">
                        {draftUi.cloudOpacity.toFixed(1)}×
                      </span>
                    </div>
                  </Row>
                  <Sub>{t.topBarSection}</Sub>
                  <Row label={t.speedLeds} hint={t.speedLedsHint}>
                    <Toggle checked={draftUi.leds} onChange={(v) => setDraftUi((u) => ({ ...u, leds: v }))} />
                  </Row>
                  <Row label={t.ledBrightness} hint={t.ledBrightnessHint}>
                    <div
                      className={
                        'flex items-center gap-2.5 ' +
                        (draftUi.leds ? '' : 'pointer-events-none opacity-40')
                      }
                    >
                      <input
                        type="range"
                        min={0}
                        max={2}
                        step={0.1}
                        value={draftUi.ledBrightness}
                        onChange={(e) => setDraftUi((u) => ({ ...u, ledBrightness: Number(e.target.value) }))}
                        className="h-1 w-28 cursor-pointer accent-accent"
                      />
                      <span className="w-8 text-right text-[11px] tabular-nums text-[var(--text-muted)]">
                        {draftUi.ledBrightness.toFixed(1)}×
                      </span>
                    </div>
                  </Row>
                  <Sub>{t.removalSection}</Sub>
                  <Row label={t.confirmBeforeRemoving} hint={t.confirmBeforeRemovingHint}>
                    <Toggle
                      checked={draftUi.confirmRemove}
                      onChange={(v) => setDraftUi((u) => ({ ...u, confirmRemove: v }))}
                    />
                  </Row>
                  <Sub>{t.windowTraySection}</Sub>
                  <Row label={t.closeToTray} hint={t.closeToTrayHint}>
                    <Toggle checked={draft.closeToTray} onChange={(v) => set('closeToTray', v)} />
                  </Row>
                  <Sub>{t.completionSection}</Sub>
                  <Row label={t.notifyOnComplete} hint={t.notifyOnCompleteHint}>
                    <Toggle
                      checked={draft.notifyOnComplete}
                      onChange={(v) => set('notifyOnComplete', v)}
                    />
                  </Row>
                  <Row label={t.onCompleteAction} hint={t.onCompleteActionHint}>
                    <Select
                      value={draft.onCompleteAction}
                      className="h-8 w-[240px] text-[12px]"
                      options={[
                        { value: 'none', label: t.onCompleteNone },
                        { value: 'openFolder', label: t.onCompleteOpenFolder },
                        { value: 'sleep', label: t.onCompleteSleep },
                        { value: 'shutdown', label: t.onCompleteShutdown },
                        { value: 'quit', label: t.onCompleteQuit },
                      ]}
                      onChange={(v) => set('onCompleteAction', v as Settings['onCompleteAction'])}
                    />
                  </Row>
                </Group>
              )}

              {cat === 'downloads' && (
                <Group>
                  <Sub>{t.storageSection}</Sub>
                  <Row label={t.defaultDownloadFolder} hint={t.defaultDownloadFolderHint}>
                    <div className="flex items-center gap-2">
                      <input
                        type="text"
                        value={draft.downloadDir}
                        onChange={(e) => set('downloadDir', e.target.value)}
                        className="input h-8 w-[240px] text-[12px]"
                      />
                      <button className="btn-ghost !px-2 !py-1.5" onClick={() => void chooseDir()} data-tip={t.chooseFolder} aria-label={t.chooseFolder}>
                        <Folder size={13} />
                      </button>
                    </div>
                  </Row>
                  <Sub>{t.downloadQueueSection}</Sub>
                  <Row label={t.simultaneousDownloads} hint={t.simultaneousDownloadsHint}>
                    <NumberInput
                      value={draft.maxActiveDownloads}
                      onChange={(v) => set('maxActiveDownloads', Math.max(0, Math.min(50, v || 0)))}
                      min={0}
                      max={50}
                    />
                  </Row>
                  <Sub>{t.seedingSection}</Sub>
                  <Row label={t.seedRatioLimit} hint={t.seedLimitHint}>
                    <NumberInput
                      value={draft.seedRatioLimit}
                      onChange={(v) => set('seedRatioLimit', clampRatio(v))}
                      min={0}
                      max={100}
                    />
                  </Row>
                  <Row label={t.seedTimeLimit} hint={t.seedLimitHint}>
                    <NumberInput
                      value={draft.seedTimeLimitMinutes}
                      onChange={(v) => set('seedTimeLimitMinutes', Math.max(0, Math.min(525600, Math.round(v) || 0)))}
                      min={0}
                      max={525600}
                      suffix={t.minutesShort}
                    />
                  </Row>
                </Group>
              )}

              {cat === 'speed' && (
                <Group>
                  <Sub>{t.globalLimitsSection}</Sub>
                  <Row label={t.downloadLimit} hint={t.unlimitedHint}>
                    <NumberInput
                      value={draft.maxDownloadSpeed}
                      onChange={(v) => set('maxDownloadSpeed', Math.max(0, v || 0))}
                      min={0}
                      suffix="KB/s"
                    />
                  </Row>
                  <Row label={t.uploadLimit} hint={t.unlimitedHint}>
                    <NumberInput
                      value={draft.maxUploadSpeed}
                      onChange={(v) => set('maxUploadSpeed', Math.max(0, v || 0))}
                      min={0}
                      suffix="KB/s"
                    />
                  </Row>
                </Group>
              )}

              {cat === 'connection' && (
                <>
                  <Group>
                    <Sub>{t.networkSection}</Sub>
                    <Row label={t.listenPort} hint={t.listenPortHint}>
                      <NumberInput
                        value={draft.listenPort}
                        onChange={(v) => set('listenPort', Math.max(1024, Math.min(65535, v || 1024)))}
                        min={1024}
                        max={65535}
                      />
                    </Row>
                    <Row label={t.upnp} hint={t.upnpHint}>
                      <Toggle checked={draft.upnp} onChange={(v) => set('upnp', v)} />
                    </Row>
                    <Row label={t.ipv6} hint={t.ipv6Hint}>
                      <Toggle checked={draft.ipv6} onChange={(v) => set('ipv6', v)} />
                    </Row>
                    <Row label={t.utp} hint={t.utpHint}>
                      <Toggle checked={draft.utp} onChange={(v) => set('utp', v)} />
                    </Row>
                    <Sub>{t.connectionsSection}</Sub>
                    <Row label={t.maxPeersPerTorrent} hint={t.maxPeersPerTorrentHint}>
                      <NumberInput
                        value={draft.maxPeersPerTorrent}
                        onChange={(v) => set('maxPeersPerTorrent', Math.max(0, Math.min(500, v || 0)))}
                        min={0}
                        max={500}
                      />
                    </Row>
                    <Row label={t.socks5Proxy} hint={t.socks5ProxyHint}>
                      <input
                        value={draft.proxyUrl}
                        onChange={(e) => set('proxyUrl', e.target.value)}
                        placeholder={t.noProxyPlaceholder}
                        spellCheck={false}
                        className="input h-8 w-[200px] text-[12px]"
                      />
                    </Row>
                    <Sub>{t.privacySection}</Sub>
                    <Row label={t.ipBlocklist} hint={t.ipBlocklistHint}>
                      <div className="flex items-center gap-2">
                        <input
                          value={draft.blocklistPath}
                          onChange={(e) => set('blocklistPath', e.target.value)}
                          placeholder={t.noFilePlaceholder}
                          spellCheck={false}
                          className="input h-8 w-[200px] text-[12px]"
                        />
                      </div>
                    </Row>
                  </Group>

                  <p className="max-w-[480px] text-[10.5px] leading-relaxed text-[var(--text-faint)]">
                    {t.portInUse(stats.port)}
                    {stats.port !== null && stats.port !== settings.listenPort ? t.portOccupied : ''}
                    {stats.dhtNodes !== null ? t.dhtNodes(stats.dhtNodes) : ''}
                  </p>
                  {pendingRestart.length > 0 && (
                    <div className="max-w-[480px] rounded-lg border border-amber-400/25 bg-amber-400/[0.07] px-3 py-2.5 text-[11.5px] text-amber-200/90">
                      <div className="flex items-start gap-2">
                        <ShieldAlert size={13} className="mt-[1px] shrink-0" />
                        <div className="space-y-1">
                          <p>{t.pendingRestartTitle(pendingRestart.join(', '))}</p>
                          <p className="text-[var(--text-faint)]">{t.pendingRestartHint}</p>
                        </div>
                      </div>
                      <button className="btn-ghost mt-2 !h-7 !text-[11.5px]" onClick={() => void restartEngine()}>
                        {t.restartEngineNow}
                      </button>
                    </div>
                  )}
                </>
              )}

              {cat === 'bittorrent' && (
                <Group>
                  <Sub>{t.peerDiscovery}</Sub>
                  <Row label={t.dhtLabel} hint={t.dhtHint}>
                    <Toggle checked={draft.dht} onChange={(v) => set('dht', v)} />
                  </Row>
                  <Row label={t.lsdLabel} hint={t.lsdHint}>
                    <Toggle checked={draft.lsd} onChange={(v) => set('lsd', v)} />
                  </Row>
                </Group>
              )}

              {error && (
                <div className="max-w-[480px] rounded-lg border border-coral/25 bg-coral/10 px-3 py-2 text-[12px] text-coral">
                  {error}
                </div>
              )}
            </div>
          </div>
        </div>

        <div className="mt-2 flex items-center justify-between gap-3 border-t border-line px-5 py-3">
          <button
            className="flex items-center gap-1.5 px-1 text-[11.5px] text-[var(--text-faint)] transition-colors hover:text-[var(--text-muted)] disabled:opacity-40"
            disabled={saving}
            onClick={() => {
              setDraft((current) => ({
                ...defaultSettings,
                downloadDir: current.downloadDir || defaultSettings.downloadDir,
              }));
              setDraftUi(defaultUi);
            }}
          >
            <RotateCcw size={12} />
            <span>{t.restoreDefaults}</span>
          </button>
          <div className="flex items-center gap-2">
            <button className="btn-ghost" onClick={close} disabled={saving}>
              {t.cancel}
            </button>
            {restartNeeded && (
              <button
                className="btn-ghost"
                onClick={() => void save(false)}
                disabled={saving}
                data-tip={t.saveLaterTip}
              >
                {t.saveLater}
              </button>
            )}
            <button className="btn-primary" onClick={() => void save(restartNeeded)} disabled={saving}>
              {saving && <Loader2 size={13} className="animate-spin" />}
              {restartNeeded ? t.saveAndRestart : t.saveChanges}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
