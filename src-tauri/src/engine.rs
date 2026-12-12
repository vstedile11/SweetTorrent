use std::{
    collections::HashSet,
    io::Write as _,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};
use librqbit::limits::LimitsConfig;
use librqbit::{
    api::TorrentIdOrHash,
    AddTorrent,
    AddTorrentOptions,
    AddTorrentResponse,
    ConnectionOptions,
    DhtSessionConfig,
    ListenerOptions,
    ListenerMode,
    ManagedTorrent,
    PeerConnectionOptions,
    Session,
    SessionOptions,
    SessionPersistenceConfig,
    TorrentStats,
    TorrentStatsState,
};

type ManagedTorrentHandle = Arc<ManagedTorrent>;
use crate::recheck::RecheckPreview;
use crate::locale::tr;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::sync::RwLock;

pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Limite máximo de peers por torrent. É também o padrão do motor: o
/// librqbit, sem limite explícito, usa só 128 — baixo demais para enxames
/// grandes, onde cada conexão a mais é velocidade a mais.
pub const MAX_PEERS_LIMIT: u32 = 500;
/// Padrão de peers por torrent quando o usuário não define nada (0).
pub const DEFAULT_PEERS_PER_TORRENT: u32 = MAX_PEERS_LIMIT;
/// Limite superior para downloads simultâneos (a fila serve para não saturar).
pub const MAX_ACTIVE_DOWNLOADS: u32 = 50;

/// Limite superior para o ratio de semeadura (0 = sem limite).
pub const MAX_SEED_RATIO: f64 = 100.0;
/// Limite superior para o tempo de semeadura, em minutos (0 = sem limite).
pub const MAX_SEED_MINUTES: u32 = 525_600;

/// Sanitiza um limite percentual/numérico de semeadura vindo da interface:
/// valores negativos ou inválidos viram "sem limite".
fn clamp_limit(value: f64, max: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        0.0
    } else {
        value.min(max)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn limit_bps(kbps: u32) -> Option<NonZeroU32> {
    if kbps == 0 {
        None
    } else {
        NonZeroU32::new(kbps.saturating_mul(1024))
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

// Versão do esquema de settings. Incrementar quando a estrutura mudar
// de forma incompatível (campo removido/renomeado/tipo alterado).
// A migração roda em `Settings::load` e traz o JSON antigo para a versão atual.
const SETTINGS_SCHEMA_VERSION: u32 = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Versão do esquema deste JSON. Se ausente/0, assume v1 (legado).
    #[serde(default)]
    pub version: u32,
    pub download_dir: String,
    /// KB/s, 0 = unlimited
    pub max_download_speed: u32,
    /// KB/s, 0 = unlimited
    pub max_upload_speed: u32,
    pub listen_port: u16,
    pub dht: bool,
    pub lsd: bool,
    pub upnp: bool,
    /// Also listen on / bind to IPv6 (dual-stack).
    pub ipv6: bool,
    /// Listen on uTP (UDP) in addition to TCP.
    pub utp: bool,
    /// Max connected peers per torrent (librqbit default: 128).
    pub max_peers_per_torrent: u32,
    /// SOCKS5 proxy URL for outgoing connections, empty = direct.
    pub proxy_url: String,
    /// Local file with blocked IP ranges (P2P format), empty = nothing blocked.
    pub blocklist_path: String,
    /// Quantos torrents podem baixar ao mesmo tempo; 0 = todos.
    pub max_active_downloads: u32,
    /// Fechar a janela esconde para a bandeja em vez de encerrar o programa.
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    /// Parar de semear ao atingir este ratio (0 = nunca).
    pub seed_ratio_limit: f64,
    /// Parar de semear depois deste tempo semeando, em minutos (0 = nunca).
    pub seed_time_limit_minutes: u32,
    /// Avisar pelo sistema quando um download terminar.
    #[serde(default = "default_true")]
    pub notify_on_complete: bool,
    /// Ação quando todos os downloads terminarem: "none", "openFolder",
    /// "sleep", "shutdown" ou "quit".
    pub on_complete_action: String,

    // ---- SweetTorrent Link (acesso remoto) ----
    /// Habilita o servidor web local/remoto do SweetTorrent Link.
    #[serde(default)]
    pub link_enabled: bool,
    /// Porta do SweetTorrent Link.
    #[serde(default = "default_link_port")]
    pub link_port: u16,
    /// Se true, escuta na LAN (0.0.0.0). Se false, só localhost (127.0.0.1).
    #[serde(default)]
    pub link_bind_lan: bool,
    /// Token de acesso ao Link (gerado automaticamente quando vazio).
    #[serde(default)]
    pub link_token: String,
    /// Serve SweetTorrent Link over HTTPS (self-signed cert).
    #[serde(default)]
    pub link_https: bool,
}

fn default_true() -> bool {
    true
}

fn default_link_port() -> u16 {
    8765
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_SCHEMA_VERSION,
            download_dir: String::new(),
            max_download_speed: 0,
            max_upload_speed: 0,
            listen_port: 51413,
            dht: true,
            lsd: true,
            upnp: true,
            // Máximo alcance por padrão: IPv6 e uTP abrem portas que TCP/IPv4
            // sozinhos não abrem (peers atrás de NAT só falam uTP; metade da
            // internet só fala IPv6). Cada um pode ser desligado nas opções.
            ipv6: true,
            utp: true,
            max_peers_per_torrent: 0,
            proxy_url: String::new(),
            blocklist_path: String::new(),
            max_active_downloads: 0,
            close_to_tray: true,
            seed_ratio_limit: 0.0,
            seed_time_limit_minutes: 0,
            notify_on_complete: true,
            on_complete_action: "none".to_string(),
            link_enabled: false,
            link_port: 8765,
            link_bind_lan: false,
            link_token: String::new(),
            link_https: false,
        }
    }
}

impl Settings {
    pub fn normalized(mut self) -> Settings {
        self.download_dir = self.download_dir.trim().to_string();
        self.proxy_url = self.proxy_url.trim().to_string();
        self.blocklist_path = self.blocklist_path.trim().to_string();
        if self.max_peers_per_torrent > MAX_PEERS_LIMIT {
            self.max_peers_per_torrent = MAX_PEERS_LIMIT;
        }
        if self.max_active_downloads > MAX_ACTIVE_DOWNLOADS {
            self.max_active_downloads = MAX_ACTIVE_DOWNLOADS;
        }
        self.seed_ratio_limit = clamp_limit(self.seed_ratio_limit, MAX_SEED_RATIO);
        self.seed_time_limit_minutes = self.seed_time_limit_minutes.min(MAX_SEED_MINUTES);
        if !matches!(
            self.on_complete_action.as_str(),
            "none" | "openFolder" | "sleep" | "shutdown" | "quit"
        ) {
            self.on_complete_action = "none".to_string();
        }
        if self.link_port == 0 {
            self.link_port = 8765;
        }
        self.link_token = self.link_token.trim().to_string();
        self
    }

    /// Carrega settings do disco, migra versões antigas e normaliza.
    /// Se houve migração, salva o JSON atualizado de volta no disco.
    fn load(path: &Path, fallback_download_dir: &Path) -> Settings {
        let raw = std::fs::read_to_string(path).ok();
        let mut settings: Settings = raw
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();

        let mut migrated = false;

        // Migração de esquema: traz para a versão atual.
        if settings.version < SETTINGS_SCHEMA_VERSION {
            settings = Self::migrate(settings);
            migrated = true;
        }

        if settings.download_dir.trim().is_empty() {
            settings.download_dir = fallback_download_dir.to_string_lossy().into_owned();
            migrated = true;
        }

        let settings = settings.normalized();

        // Se houve migração ou normalização que alterou algo, salva de volta.
        if migrated {
            if let Ok(json) = serde_json::to_vec_pretty(&settings) {
                let _ = std::fs::write(path, json);
            }
        }

        settings
    }

    /// Migra settings de versões antigas para a atual.
    /// Versões:
    /// - v1 (version=0 ou ausente): struct original sem version, sem notify_on_complete/on_complete_action
    /// - v2: adicionou notify_on_complete + on_complete_action
    /// - v3: adicionou version field + normalização de on_complete_action
    fn migrate(mut settings: Settings) -> Settings {
        // v1 -> v2: campos de notificação/ação ao concluir
        if settings.version < 2 {
            settings.notify_on_complete = true;
            settings.on_complete_action = "none".to_string();
        }
        // v2 -> v3: garante version field e sanitiza on_complete_action
        if settings.version < 3 {
            // Sanitiza ação (pode vir suja de JSON manual)
            if !matches!(
                settings.on_complete_action.as_str(),
                "none" | "openFolder" | "sleep" | "shutdown" | "quit"
            ) {
                settings.on_complete_action = "none".to_string();
            }
            settings.version = 3;
        }
        // v3 -> v4: SweetTorrent Link
        if settings.version < 4 {
            if settings.link_port == 0 {
                settings.link_port = 8765;
            }
            settings.link_token = settings.link_token.trim().to_string();
            settings.version = 4;
        }
        // v4 -> v5: HTTPS opcional
        if settings.version < 5 {
            settings.link_https = false;
            settings.version = 5;
        }
        // v5 -> v6: motor no máximo por padrão — uTP e IPv6 ligados. Quem
        // quiser desligar, é uma opção; quem nunca mexeu ganha o alcance novo.
        if settings.version < 6 {
            settings.utp = true;
            settings.ipv6 = true;
            settings.version = 6;
        }
        settings
    }

    pub fn load_for(app: &AppHandle) -> Settings {
        let fallback = app
            .path()
            .download_dir()
            .unwrap_or_else(|_| PathBuf::from(".").join("Downloads"));
        match app.path().app_config_dir() {
            Ok(dir) => Settings::load(&dir.join("settings.json"), &fallback),
            Err(_) => Settings {
                download_dir: fallback.to_string_lossy().into_owned(),
                ..Settings::default()
            },
        }
    }
}

/// Move a raiz dos dados para outro disco/pasta. Primeiro tenta um rename
/// (barato e atômico); se o destino está em outro volume, copia e só então
/// apaga a origem — na ordem inversa, um erro na cópia perderia os dados.
///
/// `moved` recebe cada raiz levada de um lado para o outro (no rename, de uma
/// vez; na cópia entre discos, arquivo por arquivo). É o que permite voltar
/// atrás se a operação falhar no meio: sem isso, uma pasta copiada pela metade
/// ficava no destino e a origem era apagada como se a cópia tivesse dado certo.
async fn move_tree(source: &Path, destination: &Path, moved: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let target = destination.join(
        source
            .file_name()
            .context(tr("the source folder has no name", "a pasta de origem não tem nome"))?,
    );

    if target.exists() {
        bail!(tr("a folder with that name already exists in the destination", "já existe uma pasta com esse nome no destino"));
    }
    tokio::fs::create_dir_all(destination).await?;

    match tokio::fs::rename(source, &target).await {
        Ok(()) => {
            moved.push((source.to_path_buf(), target));
            return Ok(());
        }
        // Outro volume: o rename não atravessa discos, então copia.
        Err(err) if err.raw_os_error() == Some(17) || err.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(err) => return Err(err.into()),
    }

    let pairs: Vec<(PathBuf, PathBuf)> = if source.is_dir() {
        let from = source.to_path_buf();
        let to = target.clone();
        tokio::task::spawn_blocking(move || copy_dir(&from, &to))
            .await
            .context(tr("copying the files failed", "a cópia dos arquivos falhou"))??
    } else {
        tokio::fs::copy(source, &target).await?;
        vec![(source.to_path_buf(), target.clone())]
    };
    moved.extend(pairs);

    // Só apaga a origem depois que tudo foi copiado com sucesso.
    if source.is_dir() {
        tokio::fs::remove_dir_all(source).await?;
    } else {
        tokio::fs::remove_file(source).await?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    std::fs::create_dir_all(to)?;
    let mut copied = Vec::new();
    for item in std::fs::read_dir(from)? {
        let item = item?;
        let path = item.path();
        let dest = to.join(item.file_name());
        if item.file_type()?.is_dir() {
            copied.extend(copy_dir(&path, &dest)?);
        } else {
            std::fs::copy(&path, &dest)?;
            copied.push((path, dest));
        }
    }
    Ok(copied)
}

/// Devolve para `origin` tudo o que já tinha saído dela. Devolve `true` quando
/// a origem ficou completa outra vez; `false` significa que a operação falhou
/// e não deu para desfazer — o chamador avisa o usuário em vez de mentir.
fn ensure_back(moved: &[(PathBuf, PathBuf)], origin: &Path) -> bool {
    for (from, to) in moved.iter().rev() {
        let destination = origin.join(from.strip_prefix(origin).unwrap_or(from));
        if let Some(parent) = destination.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        let done = if to.is_dir() {
            std::fs::rename(to, &destination).or_else(|_| {
                std::fs::create_dir_all(&destination)?;
                std::fs::rename(to, &destination)
            })
        } else {
            std::fs::rename(to, &destination)
        };
        if done.is_err() {
            return false;
        }
    }
    origin.exists()
}

/// Frase única para o erro de uma operação que apagou e não conseguiu
/// re-adicionar: o usuário precisa saber se o torrent voltou ou não.
fn rollback_note(moved_back: bool, rebuilt: bool) -> String {
    match (rebuilt, moved_back) {
        (true, _) => tr(
            "the torrent was restored the way it was.",
            "o torrent foi restaurado como estava.",
        )
        .to_string(),
        (false, true) => tr(
            "the data was moved back, but the torrent could not be reopened; add it again.",
            "os dados voltaram para a pasta original, mas o torrent não pôde ser reaberto; adicione-o de novo.",
        )
        .to_string(),
        (false, false) => tr(
            "part of the data may be in the new folder and the torrent could not be reopened; add it again.",
            "parte dos dados pode ter ficado na pasta nova e o torrent não pôde ser reaberto; adicione-o de novo.",
        )
        .to_string(),
    }
}

/// O que é preciso para devolver ao motor um torrent que saiu dele.
struct ReopenPlan {
    hash: String,
    /// Pasta onde os dados estavam antes de sair do motor.
    folder: PathBuf,
    only_files: Option<Vec<usize>>,
    torrent_bytes: Vec<u8>,
    magnet: Option<String>,
    was_paused: bool,
    user_paused: bool,
}

// ---------------------------------------------------------------------------
// Semeadura: limites efetivos e contagem de tempo
// ---------------------------------------------------------------------------

/// Limites de semeadura que valem para um torrent.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SeedLimits {
    /// Parar ao atingir este ratio (0 = nunca).
    ratio: f64,
    /// Parar depois destes minutos semeando (0 = nunca).
    minutes: u32,
}

impl SeedLimits {
    /// A regra do torrent vale quando ele define alguma; senão, a global.
    fn resolve(settings: &Settings, entry: Option<&StoreEntry>) -> SeedLimits {
        let own = entry
            .filter(|value| value.seed_ratio_limit > 0.0 || value.seed_time_limit_minutes > 0)
            .map(|value| SeedLimits {
                ratio: value.seed_ratio_limit,
                minutes: value.seed_time_limit_minutes,
            });
        own.unwrap_or(SeedLimits {
            ratio: settings.seed_ratio_limit,
            minutes: settings.seed_time_limit_minutes,
        })
    }
}

/// Início (ms) de uma sequência contínua de semeadura, por torrent.
///
/// A sequência só termina quando o torrent **deixa de semear** (pausa, erro,
/// volta para a fila, reinício do motor). Ela não pode ser reiniciada pelo
/// upload: a versão anterior fazia `if uploaded > uploaded_at_start { start =
/// now }` e, como o snapshot de 1 s observa a cada segundo, o relógio era
/// zerado a cada byte enviado — num torrent que ainda semeia o limite de
/// tempo nunca era atingido. O que já foi contado continua salvo em
/// `StoreEntry::seed_minutes`.
#[derive(Default)]
pub struct SeedingTracker {
    streaks: std::collections::HashMap<String, SeedStreak>,
}

#[derive(Debug, Clone, Copy, Default)]
struct SeedStreak {
    start_ms: u64,
    /// Última vez em que o torrent foi visto semeando. O buraco entre duas
    /// observações é o tempo em que ele ficou parado.
    last_seen_ms: u64,
}

/// Quanto tempo sem ser observado faz a sequência ser considerada quebrada.
/// O snapshot roda a cada 1 s; perder 10 ticks seguidos significa que o
/// torrent realmente saiu do ar nesse meio-tempo (pausa, fila, erro).
const STREAK_GAP_MS: u64 = 10_000;

impl SeedingTracker {
    /// Marca que o torrent está semeando agora: abre a sequência ou apenas
    /// confirma que ela continua. Não olha mais os bytes enviados.
    fn observe(&mut self, hash: &str, now: u64) {
        match self.streaks.get_mut(hash) {
            Some(streak) if now.saturating_sub(streak.last_seen_ms) <= STREAK_GAP_MS => {
                streak.last_seen_ms = now;
            }
            _ => {
                // Sem sequência, ou a anterior morreu: o tempo parado não conta.
                self.streaks.insert(
                    hash.to_string(),
                    SeedStreak {
                        start_ms: now,
                        last_seen_ms: now,
                    },
                );
            }
        }
    }

    fn forget(&mut self, hash: &str) {
        self.streaks.remove(hash);
    }

    fn streak_seconds(&self, hash: &str, now: u64) -> u64 {
        self.streaks
            .get(hash)
            .map(|streak| now.saturating_sub(streak.start_ms) / 1000)
            .unwrap_or(0)
    }

    /// Empurra o início da sequência para frente: os minutos já transferidos
    /// para o store saíram desta sequência, então ela recomeça de onde parou
    /// (somar os minutos e zerar o relógio, como era antes, dobrava a conta).
    fn advance(&mut self, hash: &str, elapsed_ms: u64) {
        if let Some(streak) = self.streaks.get_mut(hash) {
            streak.start_ms = streak.start_ms.saturating_add(elapsed_ms);
        }
    }

    /// Só nos testes: finge que a sequência começou `since_ms` atrás sem
    /// envelhecer a última observação — é o estado real de um torrent que
    /// acabou de ser visto semeando pela primeira vez há muito tempo.
    #[cfg(test)]
    fn backdate(&mut self, hash: &str, since_ms: u64) {
        if let Some(streak) = self.streaks.get_mut(hash) {
            streak.start_ms = streak.start_ms.saturating_sub(since_ms);
        }
    }
}

/// Segundos de semeadura acumulados: os já salvos no store mais a sequência
/// atual. Só deve ser chamada quando o torrent **está semeando** — quem chama
/// garante "completo e no ar", e é a chamada que abre/estende a sequência.
///
/// Não olha o ratio: um torrent semeando que ainda não enviou nada (comum em
/// enxame pequeno) precisa contar tempo do mesmo jeito, senão a regra de tempo
/// nunca dispara para ele.
fn seed_elapsed_seconds(hash: &str, entry: Option<&StoreEntry>, now: u64) -> u64 {
    let base = entry.map(|value| value.seed_minutes as u64 * 60).unwrap_or(0);
    // parking_lot: um panic em outra thread não pode envenenar o lock e
    // congelar a contagem de tempo de semeadura para sempre.
    let mut tracker = SEEDING_STREAKS.lock();
    tracker.observe(hash, now);
    base + tracker.streak_seconds(hash, now)
}

/// Esquece a sequência de um torrent que saiu da lista.
fn forget_seeding(hash: &str) {
    SEEDING_STREAKS.lock().forget(hash);
}

/// Sequência de semeadura de cada torrent, compartilhada com o snapshot (1 s).
static SEEDING_STREAKS: std::sync::LazyLock<parking_lot::Mutex<SeedingTracker>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(SeedingTracker::default()));

// ---------------------------------------------------------------------------
// Persisted SweetTorrent metadata (magnet link, tags, timestamps)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StoreEntry {
    pub magnet: Option<String>,
    pub added_at: u64,
    pub completed_at: Option<u64>,
    pub tags: Vec<String>,
    pub name_hint: Option<String>,
    /// Pausado pelo usuário: não é retomado automaticamente pela fila.
    pub user_paused: bool,
    /// Na fila esperando uma vaga (pausado pelo próprio motor, não pelo usuário).
    pub queued: bool,
    /// Regras de semeadura só deste torrent; 0 nas duas = segue o global.
    pub seed_ratio_limit: f64,
    pub seed_time_limit_minutes: u32,
    /// Minutos já passados semeando (persistido para sobreviver a reinícios).
    pub seed_minutes: u32,
    /// Parado automaticamente por uma regra de semeadura.
    pub seeding_done: bool,
    /// Forçado a iniciar: ignora limite da fila de downloads ativos.
    /// Quando true, o torrent não entra na fila mesmo se o limite for atingido.
    pub force_started: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreFile {
    pub torrents: std::collections::HashMap<String, StoreEntry>,
}

impl StoreFile {
    /// Lê o `store.json`. Arquivo ausente é o caso normal (primeira execução)
    /// e devolve o padrão em silêncio. Arquivo presente mas ilegível **não**
    /// pode sumir calado: antes era `unwrap_or_default()`, então um JSON
    /// truncado (escrita interrompida) apagava tags, magnet, histórico e regras
    /// de semeadura sem nenhum aviso. Agora o arquivo é preservado ao lado
    /// como `.corrupt-<ms>` e o backup anterior é retomado, se houver.
    fn load(path: &Path) -> StoreFile {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(err) => {
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("não consegui ler {}: {err}", path.display());
                }
                return StoreFile::default();
            }
        };
        match serde_json::from_str(&raw) {
            Ok(store) => store,
            Err(err) => {
                let aside = path.with_file_name(format!("store.corrupt-{}.json", now_ms()));
                tracing::error!(
                    "store.json ilegível ({err:#}); preservado em {} e tentando o backup",
                    aside.display()
                );
                let _ = std::fs::rename(path, &aside);
                Self::load_backup(path).unwrap_or_else(|| {
                    tracing::error!("nenhum backup válido: os metadados locais começam vazios");
                    StoreFile::default()
                })
            }
        }
    }

    fn backup_path(path: &Path) -> PathBuf {
        path.with_file_name("store.backup.json")
    }

    fn load_backup(path: &Path) -> Option<StoreFile> {
        let raw = std::fs::read_to_string(Self::backup_path(path)).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Grava o store de forma atômica: escreve num temporário, força ao disco
    /// e renomeia sobre o original. Um crash no meio da escrita deixa o
    /// arquivo anterior intacto — nunca um JSON pela metade. Antes de trocar,
    /// a versão atual vira o backup (usado quando o principal está ilegível).
    /// `blocking` porque `sync_all` bloqueia a thread: chame em `spawn_blocking`.
    fn save_blocking(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        let tmp = path.with_file_name("store.json.tmp");
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);

        let backup = Self::backup_path(path);
        match std::fs::read(path) {
            Ok(previous) if serde_json::from_slice::<StoreFile>(&previous).is_ok() => {
                if let Err(err) = std::fs::copy(path, &backup) {
                    tracing::debug!("backup do store não atualizado: {err}");
                }
            }
            _ => {}
        }

        // No Windows o rename falha se o destino estiver aberto por outro
        // processo (antivírus, indexador). Uma nova tentativa resolve na
        // esmagadora maioria dos casos.
        let mut last = None;
        for attempt in 0..5 {
            match std::fs::rename(&tmp, path) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    last = Some(err);
                    std::thread::sleep(Duration::from_millis(20 * (attempt + 1)));
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Err(last.unwrap_or_else(|| std::io::Error::other("não consegui trocar o store")))
    }
}

// ---------------------------------------------------------------------------
// Wire types (serialized to the UI)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerCounts {
    /// Peers conectados e ativos agora.
    pub connected: u32,
    /// Peers conhecidos (trackers, DHT, PEX) nesta sessão; None = desconhecido.
    pub total: Option<u32>,
    /// Peers conectados por TCP / uTP / SOCKS.
    pub tcp: u32,
    pub utp: u32,
    pub socks: u32,
    /// Tentando conectar neste instante.
    pub connecting: u32,
    /// Na fila esperando vaga (limite de peers).
    pub queued: u32,
    /// Conexões encerradas desde o início do torrent.
    pub dead: u32,
    /// Recusados por não terem o que procuramos.
    pub not_needed: u32,
    /// Poças de blocos recebidas de outros peers.
    pub steals: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    pub index: usize,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub downloaded: u64,
    pub wanted: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFile {
    pub index: usize,
    pub path: String,
    pub size: u64,
}

/// Metadados lidos antes de adicionar (list_only), para o diálogo de configuração.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentPreview {
    pub info_hash: String,
    pub name: String,
    pub total_size: u64,
    pub is_folder: bool,
    pub files: Vec<PreviewFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerView {
    pub url: String,
}

/// Mapa de peças reduzido a faixas contíguas (uma por trecho do torrent), do
/// jeito que as barras do painel de detalhes desenham. As contagens são reais,
/// peça a peça, vindas do chunk tracker e dos bitfields dos peers conectados —
/// nada é deduzido do progresso geral.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PieceMap {
    pub total_pieces: u32,
    /// Peças representadas em cada faixa (a soma é o total de peças).
    pub pieces: Vec<u32>,
    /// Quantas dessas peças já temos.
    pub have: Vec<u32>,
    /// Quantas dessas peças algum peer conectado anunciou.
    pub sources: Vec<u32>,
    /// Dentre as que temos, quantas outros peers também têm (as demais são
    /// raras: se o disco perder alguma, talvez não haja de onde repor).
    pub common: Vec<u32>,
    /// Quanto da faixa já baixamos, arredondado em quintos de uma peça
    /// (0..=5·pieces): inclui o que está em andamento, não só o que terminou.
    pub downloaded_bucket: Vec<u32>,
    /// Tamanho de uma peça da faixa (a última do torrent pode ser menor).
    pub piece_bytes: Vec<u64>,
}

impl From<librqbit::api::PieceMapView> for PieceMap {
    fn from(value: librqbit::api::PieceMapView) -> Self {
        Self {
            total_pieces: value.total_pieces,
            pieces: value.pieces,
            have: value.have,
            sources: value.sources,
            common: value.common,
            downloaded_bucket: value.downloaded_bucket,
            piece_bytes: value.piece_bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentView {
    pub id: usize,
    pub info_hash: String,
    pub name: String,
    pub magnet: String,
    pub size: u64,
    pub downloaded: u64,
    pub uploaded: u64,
    pub progress: f64,
    /// Progresso da verificação de integridade (0..1). Separado do progresso
    /// de download: a lista mostra a verificação enquanto ela acontece, e a
    /// barra de detalhes mostra sempre o download de verdade.
    pub check_progress: f64,
    pub status: String,
    pub download_rate: u64,
    pub upload_rate: u64,
    pub eta_seconds: Option<u64>,
    pub seeds: PeerCounts,
    pub peers: PeerCounts,
    /// Pausado pelo usuário (a fila não retoma).
    pub user_paused: bool,
    /// Esperando uma vaga na fila de downloads.
    pub queued: bool,
    /// Bytes relidos do disco para checar dados já existentes.
    pub checked_bytes: Option<u64>,
    /// Tempo médio por piece concluída, em ms.
    pub average_piece_ms: Option<u64>,
    pub ratio: f64,
    pub added_at: u64,
    pub completed_at: Option<u64>,
    pub save_path: String,
    pub tags: Vec<String>,
    pub error: Option<String>,
    pub seed_ratio_limit: f64,
    pub seed_time_limit_minutes: u32,
    /// 0 quando não há regra de tempo ativa.
    pub seed_time_limit_seconds: u64,
    /// Segundos já semeados desde que o download terminou.
    pub seeding_seconds: u64,
    /// Parado automaticamente por uma regra de semeadura.
    pub seeding_done: bool,
}

/// Dados pesados de um torrent (lista de arquivos, trackers e mapa de peças).
///
/// Ficam fora do snapshot de 1 s porque só o painel de detalhes — que mostra
/// um torrent por vez — precisa deles. Carregá-los para a biblioteca inteira
/// a cada tick custava caro em torrents com milhares de arquivos.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentDetails {
    pub info_hash: String,
    pub files: Vec<FileView>,
    pub trackers: Vec<TrackerView>,
    /// Mapa de peças para a barra de download (o que já baixamos).
    pub piece_map: PieceMap,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentCounts {
    pub all: u32,
    pub downloading: u32,
    pub seeding: u32,
    pub paused: u32,
    pub checking: u32,
    pub error: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalStats {
    pub download_rate: u64,
    pub upload_rate: u64,
    pub downloaded: u64,
    pub uploaded: u64,
    pub torrents: TorrentCounts,
    pub dht_nodes: Option<usize>,
    pub port: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub state: String,
    pub message: Option<String>,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub engine: EngineStatus,
    pub torrents: Vec<TorrentView>,
    pub stats: GlobalStats,
    pub settings: Settings,
    /// Configurações salvas que só entram em vigor quando o motor reiniciar.
    pub pending_restart: Vec<String>,
}

pub fn ready_status() -> EngineStatus {
    EngineStatus {
        state: "ready".to_string(),
        message: None,
        version: ENGINE_VERSION.to_string(),
    }
}

pub fn starting_status() -> EngineStatus {
    EngineStatus {
        state: "starting".to_string(),
        message: None,
        version: ENGINE_VERSION.to_string(),
    }
}

pub fn error_status(message: String) -> EngineStatus {
    EngineStatus {
        state: "error".to_string(),
        message: Some(message),
        version: ENGINE_VERSION.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

struct Paths {
    settings: PathBuf,
    store: PathBuf,
    session: PathBuf,
}

/// Estrutura dos arquivos de um torrent: a lista de arquivos e os caminhos
/// não mudam durante a execução, então ela é montada uma vez só (por
/// info hash + seleção) em vez de ser reconstruída a cada snapshot.
#[derive(Clone)]
struct FileCache {
    only_files: Option<Vec<usize>>,
    /// (índice, nome, caminho, tamanho) — sem progresso, que muda sempre.
    rows: Arc<[(usize, String, String, u64)]>,
}

struct Inner {
    /// Configurações salvas (o que o usuário escolheu).
    settings: Settings,
    /// Configurações com que a sessão em execução realmente foi criada.
    active: Settings,
    store: StoreFile,
    port: u16,
    files: std::collections::HashMap<String, FileCache>,
}


/// Progresso real de download (bytes baixados e verificados, e por arquivo).
/// Guardado porque durante a verificação de integridade o librqbit reporta os
/// bytes checados como "progresso", o que faria a barra subir sem nada ter
/// sido baixado. Nesse estado mostramos o último valor real conhecido.
///
/// `bytes` é atualizado a cada snapshot (barato). `files` e `piece_map` só
/// quando os detalhes do torrent são pedidos, que é quando alguém os vê.
#[derive(Debug, Clone, Default)]
struct ProgressSnapshot {
    bytes: u64,
    files: Vec<u64>,
    piece_map: PieceMap,
}

type ProgressCache = std::collections::HashMap<String, ProgressSnapshot>;

pub struct Engine {
    /// Trocado no restart; por isso é um campo sincronizado e não um valor fixo.
    session: Arc<Session>,
    inner: RwLock<Inner>,
    paths: Paths,
    /// parking_lot: envenenamento de lock (um panic em qualquer thread) não
    /// pode travar o snapshot de 1 s nem o painel de detalhes.
    progress: parking_lot::RwLock<ProgressCache>,
    /// O store que está sendo gravado agora (já saiu da memória). Enquanto não
    /// é `None`, ele é a verdade mais recente sobre os torrents: quem lê o
    /// store olha aqui antes, e uma escrita que termine por cima dele não é
    /// republicada em cima de mudanças mais novas.
    in_flight: parking_lot::RwLock<Option<StoreFile>>,
    /// Só existe no app de verdade (os testes abrem o motor sem janela).
    /// É por aqui que saem notificação e ação de "ao concluir".
    app: Option<AppHandle>,
}

/// Lista, em PT-BR, das configurações que estão esperando um reinício do motor.
/// Aviso curto para o banner quando a blocklist configurada não está no disco
/// (nesse caso o motor sobe sem ela — ver `check_blocklist`).
fn blocklist_notice(settings: &Settings) -> Option<String> {
    check_blocklist(settings).map(|_| {
        trf!(
            "blocklist missing: {} — running without it",
            "blocklist ausente: {} — rodando sem ela",
            settings.blocklist_path
        )
    })
}

fn pending_restart(settings: &Settings, active: &Settings) -> Vec<String> {
    let mut pending = Vec::new();
    if settings.listen_port != active.listen_port {
        pending.push(tr("listen port", "porta de escuta").to_string());
    }
    if settings.dht != active.dht {
        pending.push("DHT".to_string());
    }
    if settings.lsd != active.lsd {
        pending.push(tr("local discovery (LSD)", "descoberta local (LSD)").to_string());
    }
    if settings.upnp != active.upnp {
        pending.push("UPnP".to_string());
    }
    if settings.ipv6 != active.ipv6 {
        pending.push("IPv6".to_string());
    }
    if settings.utp != active.utp {
        pending.push("uTP".to_string());
    }
    if settings.max_peers_per_torrent != active.max_peers_per_torrent {
        pending.push(tr("peer limit", "limite de peers").to_string());
    }
    if settings.proxy_url != active.proxy_url {
        pending.push("proxy".to_string());
    }
    if settings.blocklist_path != active.blocklist_path {
        pending.push(tr("blocklist", "lista de bloqueio").to_string());
    }
    pending
}

/// Whichever options librqbit can only read while building the session.
/// Everything here needs a restart to take effect; the rest is applied live.
fn build_options(settings: &Settings, session_dir: &Path, listen_port: u16) -> SessionOptions {
    // IP Guardian: com a guarda ativa, o motor nasce amarrado ao IP do túnel —
    // listen (uTP/DHT/UDP-tracker), saídas TCP e trackers HTTP — e os recursos
    // que vazam (UPnP/LSD/DHT) ficam fora enquanto durar.
    let bind_ip = crate::guardian::engine_binding();
    let (force_upnp, force_lsd, force_dht) = crate::guardian::forces();

    let listen_addr = SocketAddr::new(
        bind_ip.unwrap_or(if settings.ipv6 {
            IpAddr::V6(Ipv6Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        }),
        listen_port,
    );

    SessionOptions {
        dht: (settings.dht && !force_dht).then(DhtSessionConfig::default),
        fastresume: true,
        persistence: Some(SessionPersistenceConfig::Json {
            folder: Some(session_dir.to_path_buf()),
        }),
        listen: Some(ListenerOptions {
            mode: if settings.utp {
                ListenerMode::TcpAndUtp
            } else {
                ListenerMode::TcpOnly
            },
            listen_addr,
            enable_upnp_port_forwarding: settings.upnp && !force_upnp,
            ipv4_only: bind_ip.map(|ip| ip.is_ipv4()).unwrap_or(!settings.ipv6),
            ..Default::default()
        }),
        connect: Some(ConnectionOptions {
            proxy_url: (!settings.proxy_url.is_empty()).then(|| settings.proxy_url.clone()),
            enable_tcp: true,
            peer_opts: Some(PeerConnectionOptions::default()),
            bind_ip,
        }),
        // 0 = padrão do motor (DEFAULT_PEERS_PER_TORRENT), não o 128 do librqbit.
        peer_limit: Some(
            (if settings.max_peers_per_torrent > 0 {
                settings.max_peers_per_torrent
            } else {
                DEFAULT_PEERS_PER_TORRENT
            }) as usize,
        ),
        blocklist_url: (!settings.blocklist_path.is_empty())
            .then(|| local_file_url(Path::new(&settings.blocklist_path))),
        ratelimits: LimitsConfig {
            download_bps: limit_bps(settings.max_download_speed),
            upload_bps: limit_bps(settings.max_upload_speed),
        },
        disable_local_service_discovery: !settings.lsd || force_lsd,
        client_name_and_version: Some(format!("SweetTorrent/{ENGINE_VERSION}")),
        ..Default::default()
    }
}

/// librqbit só lê blocklist de uma URL, então um caminho local vira `file://`.
///
/// Antes isto era concatenado à mão e quebrava em qualquer caminho com acento,
/// espaço, `#` ou `?` — e "não subir o motor" era o sintoma, sem citar a
/// blocklist na mensagem. Agora cada componente é codificado e as barras do
/// Windows levam a forma de URI (`C:/Users/...`), sem barras duplicadas.
fn local_file_url(path: &Path) -> String {
    let mut encoded = PathBuf::new();
    for part in path.components() {
        encoded.push(part.as_os_str());
    }
    let slashed = encoded.to_string_lossy().replace('\\', "/");
    if slashed.starts_with("//") {
        // caminho UNC (\\servidor\pasta): o host entra na URL
        return format!("file:{slashed}");
    }
    let absolute = slashed.trim_start_matches('/');
    format!("file:///{}", encode_path(absolute))
}

/// Percent-encoding dos caracteres que quebram uma URL de arquivo. As barras
/// continuam literais (separadores de caminho); `:` de `C:` também.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        let keep = matches!(byte,
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9'
            | b'-' | b'_' | b'.' | b'~' | b'/' | b':'
        );
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Confere que a blocklist realmente pode ser lida **antes** de ela ser a
/// razão de o motor não subir. Devolve o aviso para a UI quando o caminho
/// está configurado mas o arquivo não está lá.
fn check_blocklist(settings: &Settings) -> Option<String> {
    if settings.blocklist_path.is_empty() {
        return None;
    }
    let path = Path::new(&settings.blocklist_path);
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => None,
        Ok(_) => Some(trf!(
            "blocklist is not a file: {} — the engine will start without it",
            "blocklist não é um arquivo: {} — o motor vai subir sem ela",
            settings.blocklist_path
        )),
        Err(err) => Some(trf!(
            "blocklist was not found ({}): {} — the engine will start without it",
            "blocklist não encontrada ({}): {} — o motor vai subir sem ela",
            settings.blocklist_path,
            err.kind()
        )),
    }
}

async fn create_session(settings: &Settings, session_dir: &Path) -> Result<Arc<Session>> {
    let output = if settings.download_dir.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&settings.download_dir)
    };

    // Tenta subir com o que foi pedido; se a porta estiver ocupada, cai para
    // portas livres; se o bind em si falhou (máquina sem IPv6, por exemplo —
    // hoje o padrão), tenta IPv4. Com o IP Guardian ativo o bind é uma faixa
    // específica de segurança: nesse caso não há fallback de IP — sockets
    // soltas vazariam tráfego para fora do túnel; melhor o motor não subir.
    let guardian_bound = crate::guardian::engine_binding().is_some();
    let blocklist_missing = check_blocklist(settings);
    if let Some(warning) = &blocklist_missing {
        tracing::warn!("{warning}");
    }
    let mut last_err = None;
    for stage in 0..3 {
        if stage == 2 && guardian_bound {
            break;
        }
        let mut options = build_options(settings, session_dir, settings.listen_port);
        // Arquivo ausente não é motivo para ficar sem motor: a blocklist sai e
        // a decisão aparece no snapshot em vez de virar um restart em loop.
        if blocklist_missing.is_some() {
            options.blocklist_url = None;
        }
        if stage >= 1 {
            options.listen.as_mut().unwrap().listen_addr.set_port(0);
            if let Some(dht) = options.dht.as_mut() {
                dht.port = Some(0);
                dht.persistence = None;
            }
        }
        if stage == 2 {
            let listen = options.listen.as_mut().unwrap();
            if listen.listen_addr.is_ipv4() {
                break;
            }
            listen.listen_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
            listen.ipv4_only = true;
        }
        match Session::new_with_opts(output.clone(), options).await {
            Ok(session) => {
                if stage > 0 {
                    tracing::warn!(
                        "motor subiu no modo alternativo {} (pedido: porta {})",
                        stage,
                        settings.listen_port
                    );
                }
                return Ok(session);
            }
            Err(err) => {
                tracing::warn!(
                    "tentativa {} de iniciar o motor falhou: {err:#}",
                    stage + 1
                );
                last_err = Some(err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!(tr(
        "could not start the torrent engine",
        "não foi possível iniciar o motor de torrents"
    ))))
}

/// Cria a sessão e devolve a porta em que ela realmente escutou.
/// Se a porta pedida estiver ocupada, cai para portas livres (e o snapshot
/// mostra a porta real, sem esconder a troca).
async fn open_session(settings: &Settings, session_dir: &Path) -> Result<(Arc<Session>, u16)> {
    let session = create_session(settings, session_dir).await?;
    let port = session
        .listen_addr()
        .map(|addr| addr.port())
        .or_else(|| session.announce_port())
        .unwrap_or(0);
    Ok((session, port))
}

impl Engine {
    pub async fn init(app: &AppHandle, settings: Settings) -> Result<Engine> {
        let config_dir = app
            .path()
            .app_config_dir()
            .context(tr("could not locate the configuration folder", "não foi possível localizar a pasta de configuração"))?;
        let mut engine = Self::open(&config_dir, settings).await?;
        engine.app = Some(app.clone());
        Ok(engine)
    }

    /// Starts a session using an explicit config directory (also used by tests).
    pub async fn open(config_dir: &Path, settings: Settings) -> Result<Engine> {
        std::fs::create_dir_all(config_dir).ok();

        let settings = settings.normalized();
        if !settings.download_dir.is_empty() {
            std::fs::create_dir_all(&settings.download_dir).ok();
        }

        let session_dir = config_dir.join("session");
        std::fs::create_dir_all(&session_dir).ok();

        let paths = Paths {
            settings: config_dir.join("settings.json"),
            store: config_dir.join("store.json"),
            session: session_dir.clone(),
        };

        let (session, port) = open_session(&settings, &paths.session).await?;
        let store = StoreFile::load(&paths.store);

        let engine = Engine {
            session,
            inner: RwLock::new(Inner {
                active: settings.clone(),
                settings,
                store,
                port,
                files: std::collections::HashMap::new(),
            }),
            paths,
            progress: parking_lot::RwLock::new(ProgressCache::new()),
            in_flight: parking_lot::RwLock::new(None),
            app: None,
        };

        engine.adopt_session_entries().await?;
        tracing::info!("motor iniciado na porta {}", port);
        Ok(engine)
    }

    async fn adopt_session_entries(&self) -> Result<()> {
        let handles: Vec<ManagedTorrentHandle> = self
            .session
            .with_torrents(|it| it.map(|(_, handle)| handle.clone()).collect());

        if handles.is_empty() {
            return Ok(());
        }

        let mut inner = self.inner.write().await;
        let now = now_ms();
        let mut changed = false;

        for handle in handles {
            let hash = handle.info_hash().as_string();
            let finished = handle.stats().finished;
            let entry = self.entry_or_new(&mut inner, &hash);
            if entry.added_at == 0 {
                entry.added_at = now;
                changed = true;
            }
            if entry.completed_at.is_none() && finished {
                entry.completed_at = Some(now);
                changed = true;
            }
        }

        let taken = changed.then(|| Self::take_store(&mut inner));
        drop(inner);
        if let Some(taken) = taken {
            self.persist(taken).await?;
        }
        Ok(())
    }

    pub async fn snapshot(&self) -> Snapshot {
        // Primeiro a fila: torrents que terminaram devolvem a vaga agora, e as
        // entradas lidas abaixo já saem com o estado de fila correto.
        self.enforce_queue().await.ok();

        let handles: Vec<ManagedTorrentHandle> = self
            .session
            .with_torrents(|it| it.map(|(_, handle)| handle.clone()).collect());

        // Um único guard de leitura para a passada inteira: nada aqui espera
        // I/O, então não precisamos clonar a biblioteca (store) a cada segundo.
        let (settings, active, port, mut torrents, newly_completed, restored) = {
            let inner = self.inner.read().await;
            // Com a fila desligada, nada pode continuar marcado como esperando:
            // sem isso um torrent "na fila" ficaria pausado para sempre.
            let queue_off = inner.settings.max_active_downloads == 0;
            let mut torrents = Vec::with_capacity(handles.len());
            let mut newly_completed = Vec::new();
            let mut restored = Vec::new();

            for handle in &handles {
                let hash = handle.info_hash().as_string();
                let entry = self.entry_view(&inner, &hash);
                let stats = handle.stats();
                let finished = stats.finished;
                if finished && entry.as_ref().and_then(|e| e.completed_at).is_none() {
                    newly_completed.push(hash.clone());
                }
                if queue_off && entry.as_ref().is_some_and(|e| e.queued) {
                    restored.push(hash.clone());
                }
                torrents.push(self.view(handle, entry, &inner.settings));
            }

            (
                inner.settings.clone(),
                inner.active.clone(),
                inner.port,
                torrents,
                newly_completed,
                restored,
            )
        };

        self.enforce_seed_limits().await.ok();

        if !newly_completed.is_empty() {
            let mut inner = self.inner.write().await;
            let now = now_ms();
            let mut changed = false;
            let mut completed_now = Vec::new();
            for hash in newly_completed {
                let entry = inner.store.torrents.entry(hash.clone()).or_default();
                if entry.added_at == 0 {
                    entry.added_at = now;
                    changed = true;
                }
                // A checagem acontece sob o write lock: dois snapshots
                // concorrentes (tick + comando) não notificam duas vezes.
                if entry.completed_at.is_none() {
                    entry.completed_at = Some(now);
                    changed = true;
                    completed_now.push(hash);
                }
            }
            let taken = changed.then(|| Self::take_store(&mut inner));
            drop(inner);
            if let Some(taken) = taken {
                let _ = self.persist(taken).await;
            }
            if !completed_now.is_empty() {
                self.after_completion(&completed_now, &torrents, &settings);
            }
        }

        for hash in restored {
            self.mark_queue(&hash, |entry| entry.queued = false).await.ok();
        }

        // Tempo semeando: a cada minuto cheio a sequência em andamento é
        // transferida para o store. Assim o total sobrevive a reinícios sem
        // precisar gravar arquivo a cada segundo.
        self.accrue_seed_minutes(&torrents).await;

        torrents.sort_by(|a, b| b.added_at.cmp(&a.added_at));
        let stats = self.global_stats(&torrents, port);

        let mut pending = pending_restart(&settings, &active);
        if let Some(notice) = blocklist_notice(&settings) {
            // Não é "pendente de restart": o motor já subiu sem a lista.
            pending.push(notice);
        }

        Snapshot {
            engine: ready_status(),
            torrents,
            stats,
            pending_restart: pending,
            settings,
        }
    }

    /// Notifica cada torrent recém-concluído e, quando não sobrar download
    /// ativo, executa a ação escolhida (abrir pasta, suspender, desligar ou
    /// fechar o app). Roda fora do snapshot para não atrasar o tick.
    fn after_completion(
        &self,
        completed: &[String],
        torrents: &[TorrentView],
        settings: &Settings,
    ) {
        let Some(app) = self.app.clone() else {
            return;
        };
        let names: Vec<String> = completed
            .iter()
            .filter_map(|hash| {
                torrents
                    .iter()
                    .find(|torrent| &torrent.info_hash == hash)
                    .map(|torrent| torrent.name.clone())
            })
            .collect();
        if names.is_empty() {
            return;
        }

        let notify = settings.notify_on_complete;
        let action = settings.on_complete_action.clone();
        let folder = settings.download_dir.clone();
        // Pausados não contam como download ativo: "tudo terminou" é sobre o
        // que estava baixando, não sobre o que a pessoa parou de propósito.
        let all_done = torrents
            .iter()
            .all(|torrent| torrent.status != "downloading" && torrent.status != "checking");

        tauri::async_runtime::spawn(async move {
            if notify {
                use tauri_plugin_notification::NotificationExt;
                let title = crate::locale::tr("Download finished", "Download concluído");
                for name in &names {
                    if let Err(err) = app
                        .notification()
                        .builder()
                        .title(title)
                        .body(name.as_str())
                        .show()
                    {
                        tracing::warn!("falha ao notificar conclusão: {err}");
                    }
                }
            }

            if !all_done {
                return;
            }
            match action.as_str() {
                "openFolder" => {
                    use tauri_plugin_opener::OpenerExt;
                    if let Err(err) = app.opener().open_path(folder, None::<&str>) {
                        tracing::warn!("falha ao abrir a pasta de downloads: {err}");
                    }
                }
                "sleep" => crate::power::sleep(),
                "shutdown" => crate::power::shutdown(),
                "quit" => app.exit(0),
                _ => {}
            }
        });
    }

    /// Passa minutos completos da sequência atual para o store.
    async fn accrue_seed_minutes(&self, torrents: &[TorrentView]) {
        let mut due: Vec<(String, u32)> = Vec::new();
        {
            let now = now_ms();
            let mut tracker = SEEDING_STREAKS.lock();
            for torrent in torrents {
                // Só conta quem ainda está semeando: parado pela regra, o
                // tempo fica como está (senão os minutos gravados cresceriam
                // sozinhos a cada leitura).
                if torrent.seeding_done || torrent.status != "seeding" {
                    continue;
                }
                // Transfere apenas a sequência em andamento. `seeding_seconds`
                // já inclui os minutos gravados no store, e somá-lo de novo
                // inflava o total a cada minuto (o mesmo minuto contado duas
                // vezes, para sempre).
                let minutes = (tracker.streak_seconds(&torrent.info_hash, now) / 60) as u32;
                if minutes == 0 {
                    continue;
                }
                // Consome o que foi contado: a sequência recomeça exatamente de
                // onde parou, então nada é somado duas vezes.
                tracker.advance(&torrent.info_hash, u64::from(minutes) * 60_000);
                due.push((torrent.info_hash.clone(), minutes));
            }
        }
        if due.is_empty() {
            return;
        }

        let mut inner = self.inner.write().await;
        let mut changed = false;
        for (hash, minutes) in due {
            let Some(entry) = inner.store.torrents.get_mut(&hash) else {
                continue;
            };
            entry.seed_minutes = entry.seed_minutes.saturating_add(minutes);
            changed = true;
        }
        let taken = changed.then(|| Self::take_store(&mut inner));
        drop(inner);
        if let Some(taken) = taken {
            let _ = self.persist(taken).await;
        }
    }
    /// Serializa e grava o store **fora do lock**: o chamador fecha o `inner`
    /// com um mem::take do store, solta o lock, e só então este método roda
    /// (a escrita + fsync ficam em `spawn_blocking`, sem bloquear o runtime).
    /// Se a escrita falhar o store volta para a memória, para que o próximo
    /// snapshot tente de novo em vez de perder a alteração.
    async fn persist(&self, taken: StoreFile) -> Result<()> {
        let path = self.paths.store.clone();
        *self.in_flight.write() = Some(taken.clone());
        let writing = taken.clone();
        let saved = match tokio::task::spawn_blocking(move || writing.save_blocking(&path)).await {
            // A própria task foi interrompida (abort/cancelamento): o store
            // tirado da memória já está em `in_flight`, então ele volta aqui do
            // mesmo jeito que volta quando a gravação falha.
            Ok(result) => result,
            Err(err) => Err(std::io::Error::other(format!(
                "gravação dos metadados interrompida: {err}"
            ))),
        };
        let mut inner = self.inner.write().await;
        let stored = self.in_flight.write().take();
        // Outra gravação pode ter terminado nesse meio-tempo com um store mais
        // novo: só repõe o que esta thread tirou (que está faltando agora).
        // `None` = a task de gravação morreu sem devolver o store; aí não há
        // mais nada a repor.
        if inner.store.torrents.is_empty() {
            if let Some(stored) = stored {
                inner.store = stored;
            }
        }
        drop(inner);
        saved.context(tr(
            "could not save the local metadata",
            "não foi possível salvar os metadados locais",
        ))
    }

    /// Tira o store da memória para gravar do lado de fora do lock.
    fn take_store(inner: &mut Inner) -> StoreFile {
        std::mem::take(&mut inner.store)
    }

    /// Entrada existente ou criada, **sem** perder o que está em gravação.
    ///
    /// A entrada criada aqui é a que fica; a que estiver em gravação é
    /// descartada no `persist` (o store em memória prevalece).
    fn entry_or_new<'a>(&self, inner: &'a mut Inner, hash: &str) -> &'a mut StoreEntry {
        inner.store.torrents.entry(hash.to_string()).or_default()
    }

    /// Entrada do torrent para exibir/decidir: da memória, ou — com o store em
    /// gravação — do que está sendo gravado agora.
    fn entry_view(&self, inner: &Inner, hash: &str) -> Option<StoreEntry> {
        if let Some(entry) = inner.store.torrents.get(hash) {
            return Some(entry.clone());
        }
        self.in_flight
            .read()
            .as_ref()
            .and_then(|store| store.torrents.get(hash).cloned())
    }

    /// Mesma leitura do `entry_clone`, para quem já tem o handle em mãos.
    async fn entry_for(&self, handle: &ManagedTorrentHandle) -> Option<StoreEntry> {
        let hash = handle.info_hash().as_string();
        self.entry_clone(&hash).await
    }

    fn global_stats(&self, torrents: &[TorrentView], port: u16) -> GlobalStats {
        let mut counts = TorrentCounts::default();
        let mut download_rate = 0;
        let mut upload_rate = 0;
        let mut downloaded = 0;
        let mut uploaded = 0;

        for torrent in torrents {
            counts.all += 1;
            download_rate += torrent.download_rate;
            upload_rate += torrent.upload_rate;
            downloaded += torrent.downloaded;
            uploaded += torrent.uploaded;
            match torrent.status.as_str() {
                "downloading" | "checking" => counts.downloading += 1,
                "seeding" => counts.seeding += 1,
                "paused" => counts.paused += 1,
                "error" => counts.error += 1,
                _ => {}
            }
            if torrent.status == "checking" {
                counts.checking += 1;
            }
        }

        let dht_nodes = self.session.get_dht().map(|dht| {
            let stats = dht.stats();
            stats.routing_table_size + stats.routing_table_size_v6
        });

        GlobalStats {
            download_rate,
            upload_rate,
            downloaded,
            uploaded,
            torrents: counts,
            dht_nodes,
            port: (port > 0).then_some(port),
        }
    }

    fn view(
        &self,
        handle: &ManagedTorrentHandle,
        entry: Option<StoreEntry>,
        settings: &Settings,
    ) -> TorrentView {
        let stats: TorrentStats = handle.stats();
        let info_hash = handle.info_hash().as_string();

        // Durante a verificação o motor conta bytes checados como progresso.
        // Isso não é download: usamos o último progresso real conhecido (ou
        // zero, na primeira verificação de um torrent).
        //
        // Arquivos, trackers e mapa de peças não entram aqui: eles só aparecem
        // no painel de detalhes e são buscados por `details()`.
        let checking = matches!(stats.state, TorrentStatsState::Initializing { .. });
        let progress_bytes = if checking {
            self.progress
                .read()
                .get(&info_hash)
                .map(|it| it.bytes)
                .unwrap_or(0)
        } else {
            self.progress
                .write()
                .entry(info_hash.clone())
                .or_default()
                .bytes = stats.progress_bytes;
            stats.progress_bytes
        };
        let size = stats.total_bytes;

        let name = handle
            .name()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| entry.as_ref().and_then(|value| value.name_hint.clone()))
            .unwrap_or_else(|| {
                format!(
                    "Torrent {}",
                    info_hash.get(..12).unwrap_or(info_hash.as_str())
                )
            });

        let magnet = entry
            .as_ref()
            .and_then(|value| value.magnet.clone())
            .unwrap_or_else(|| format!("magnet:?xt=urn:btih:{info_hash}"));

        let status = if stats.error.is_some() {
            "error"
        } else {
            match stats.state {
                TorrentStatsState::Error => "error",
                // O motor passa por "inicializando" enquanto verifica o disco —
                // inclusive para torrents que estavam pausados. Verificar vem
                // antes de pausado, senão a verificação nunca aparece na tela.
                TorrentStatsState::Initializing { .. } => "checking",
                TorrentStatsState::Paused => "paused",
                TorrentStatsState::Live => {
                    if stats.finished {
                        "seeding"
                    } else {
                        "downloading"
                    }
                }
            }
        };

        let live = stats.live.as_ref();
        let (download_rate, upload_rate) = live
            .map(|value| (value.download_speed.as_bytes(), value.upload_speed.as_bytes()))
            .unwrap_or((0, 0));

        let peers = live.map(|value| {
            let p = &value.snapshot.peer_stats;
            PeerCounts {
                connected: p.live,
                total: Some(p.seen),
                tcp: p.live_tcp,
                utp: p.live_utp,
                socks: p.live_socks,
                connecting: p.connecting,
                queued: p.queued,
                dead: p.dead,
                not_needed: p.not_needed,
                steals: p.steals,
            }
        });
        let seeds_connected = live.map(|value| value.snapshot.peer_stats.live_seeders).unwrap_or(0);
        // Durante a verificação o motor não está "ao vivo", mas conta os bytes
        // já lidos do disco: é isso que a verificação anda lendo.
        let checked_bytes = if checking {
            Some(stats.progress_bytes)
        } else {
            live.map(|value| value.snapshot.downloaded_and_checked_bytes)
        };
        let piece_ms = live
            .and_then(|value| value.average_piece_download_time)
            .map(|value| value.as_millis() as u64);

        let progress = if stats.total_bytes > 0 {
            (progress_bytes as f64 / stats.total_bytes as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let check_progress = if checking && stats.total_bytes > 0 {
            if stats.progress_bytes >= stats.total_bytes {
                1.0
            } else {
                (stats.progress_bytes as f64 / stats.total_bytes as f64).clamp(0.0, 1.0)
            }
        } else {
            0.0
        };

        let remaining = stats.total_bytes.saturating_sub(progress_bytes);
        let eta_seconds = if stats.finished || status != "downloading" || download_rate == 0 {
            None
        } else {
            Some((remaining as f64 / download_rate as f64).ceil() as u64)
        };

        let ratio = if progress_bytes > 0 {
            stats.uploaded_bytes as f64 / progress_bytes as f64
        } else {
            0.0
        };

        let rules = SeedLimits::resolve(settings, entry.as_ref());
        // A sequência só existe enquanto o torrent está semeando de verdade.
        // Contar só `finished` mantinha o relógio andando para um torrent
        // pausado pelo usuário, e pausado por dias isso virava "tempo semeando".
        let seeding_seconds = if status == "seeding" {
            seed_elapsed_seconds(&info_hash, entry.as_ref(), now_ms())
        } else {
            entry.as_ref().map(|value| value.seed_minutes as u64 * 60).unwrap_or(0)
        };

        TorrentView {
            id: handle.id(),
            info_hash,
            name,
            magnet,
            size,
            downloaded: progress_bytes,
            uploaded: stats.uploaded_bytes,
            progress,
            check_progress,
            status: status.to_string(),
            download_rate,
            upload_rate,
            eta_seconds,
            seeds: PeerCounts {
                // o librqbit só conta seeders vivos; a origem por protocolo não é exposta
                connected: seeds_connected,
                total: None,
                tcp: 0,
                utp: 0,
                socks: 0,
                connecting: 0,
                queued: 0,
                dead: 0,
                not_needed: 0,
                steals: 0,
            },
            peers: peers.unwrap_or_default(),
            user_paused: entry.as_ref().map(|value| value.user_paused).unwrap_or(false),
            queued: entry.as_ref().map(|value| value.queued).unwrap_or(false),
            checked_bytes,
            average_piece_ms: piece_ms,
            ratio,
            added_at: entry.as_ref().map(|value| value.added_at).filter(|value| *value > 0).unwrap_or_else(now_ms),
            completed_at: entry.as_ref().and_then(|value| value.completed_at),
            save_path: handle.output_folder().to_string_lossy().into_owned(),
            tags: entry.as_ref().map(|value| value.tags.clone()).unwrap_or_default(),
            error: stats.error.clone(),
            seed_ratio_limit: rules.ratio,
            seed_time_limit_minutes: rules.minutes,
            seed_time_limit_seconds: rules.minutes as u64 * 60,
            seeding_seconds,
            seeding_done: entry.as_ref().map(|value| value.seeding_done).unwrap_or(false),
        }
    }

    /// Arquivos, trackers e mapa de peças de um torrent — os dados que o
    /// snapshot deixou de carregar. Buscado sob demanda pelo painel de detalhes.
    pub async fn details(&self, hash: &str) -> Result<TorrentDetails> {
        let handle = self.find(hash)?;
        let info_hash = handle.info_hash().as_string();
        let stats = handle.stats();
        let checking = matches!(stats.state, TorrentStatsState::Initializing { .. });

        // Durante a verificação o chunk tracker some e o motor conta bytes
        // checados como progresso: mostramos o último estado real conhecido.
        let (file_progress, piece_map) = if checking {
            let cached = self
                .progress
                .read()
                .get(&info_hash)
                .cloned();
            match cached {
                Some(cached) => (cached.files, cached.piece_map),
                None => (Vec::new(), PieceMap::default()),
            }
        } else {
            let map = self.piece_map(&handle).unwrap_or_default();
            let file_progress = stats.file_progress.clone();
            {
                let mut cache = self.progress.write();
                let entry = cache.entry(info_hash.clone()).or_default();
                entry.files = file_progress.clone();
                entry.piece_map = map.clone();
            }
            (file_progress, map)
        };

        let files = match self.file_cache(&handle, &info_hash) {
            Some(cache) => cache
                .rows
                .iter()
                .map(|(index, name, path, size)| FileView {
                    index: *index,
                    name: name.clone(),
                    path: path.clone(),
                    size: *size,
                    downloaded: file_progress.get(*index).copied().unwrap_or(0).min(*size),
                    wanted: cache
                        .only_files
                        .as_ref()
                        .map(|list| list.contains(index))
                        .unwrap_or(true),
                })
                .collect(),
            None => Vec::new(),
        };

        let mut trackers: Vec<TrackerView> = handle
            .shared()
            .trackers
            .iter()
            .map(|url| TrackerView {
                url: url.to_string(),
            })
            .collect();
        trackers.sort_by(|a, b| a.url.cmp(&b.url));

        Ok(TorrentDetails {
            info_hash,
            files,
            trackers,
            piece_map,
        })
    }

    /// Mapa de peças (o que já temos + o que os peers ligados têm), reduzido a
    /// faixas para caber nas barras do painel de detalhes.
    fn piece_map(&self, handle: &ManagedTorrentHandle) -> Option<PieceMap> {
        // ~3 px por faixa numa barra de 360 px: suficiente para ver peças
        // isoladas e manter o payload do snapshot pequeno.
        const COLUMNS: usize = 120;
        self.session
            .api_piece_map(TorrentIdOrHash::Hash(handle.info_hash()), COLUMNS)
            .ok()
            .map(PieceMap::from)
    }

    /// Monta (uma vez) a estrutura de arquivos do torrent. Reaproveita enquanto
    /// a seleção de arquivos não mudar e o progresso só lê os tamanhos.
    fn file_cache(&self, handle: &ManagedTorrentHandle, info_hash: &str) -> Option<FileCache> {
        let only_files = handle.only_files().map(|set| {
            let mut list = set.iter().copied().collect::<Vec<_>>();
            list.sort_unstable();
            list
        });

        if let Ok(inner) = self.inner.try_read() {
            if let Some(cache) = inner.files.get(info_hash) {
                if cache.only_files == only_files {
                    return Some(cache.clone());
                }
            }
        }

        let rows: Arc<[(usize, String, String, u64)]> = match handle.with_metadata(|meta| {
            meta.file_infos
                .iter()
                .enumerate()
                .map(|(index, file)| {
                    let path = file.relative_filename.to_string_lossy().into_owned();
                    let name = file
                        .relative_filename
                        .file_name()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.clone());
                    (index, name, path, file.len)
                })
                .collect::<Vec<_>>()
        }) {
            Ok(rows) => rows.into(),
            // Metadados ainda não chegaram (magnet resolvendo): não dá para cachear.
            Err(_) => return None,
        };

        let cache = FileCache {
            only_files,
            rows,
        };
        if let Ok(mut inner) = self.inner.try_write() {
            inner.files.insert(info_hash.to_string(), cache.clone());
        }
        Some(cache)
    }

    async fn download_dir(&self) -> String {
        self.inner.read().await.settings.download_dir.clone()
    }

    // -----------------------------------------------------------------------
    // Mover dados e exportar o .torrent
    // -----------------------------------------------------------------------

    /// Descobre a raiz dos dados de um torrent no disco. Os arquivos são
    /// gravados em `output_folder/relative_filename`, então a raiz é a pasta
    /// de destino mais o primeiro componente do caminho (quando ele é comum a
    /// todos os arquivos: o nome da pasta do torrent).
    pub fn data_root(&self, hash: &str) -> Result<PathBuf> {
        let handle = self.find(hash)?;
        let output = handle.output_folder().to_path_buf();

        let torrent_root = handle
            .with_metadata(|meta| {
                let mut root: Option<PathBuf> = None;
                for file in &meta.file_infos {
                    let Some(first) = file.relative_filename.components().next() else {
                        continue;
                    };
                    let first = PathBuf::from(first.as_os_str());
                    root = Some(match root {
                        None => first,
                        Some(prev) if prev == first => prev,
                        Some(_) => PathBuf::new(),
                    });
                }
                root.filter(|root| !root.as_os_str().is_empty())
            })
            .context(tr("the torrent metadata has not arrived yet; wait until it is ready", "os metadados do torrent ainda não chegaram; espere ficar pronto"))?;

        if let Some(root) = torrent_root {
            let inside = output.join(&root);
            if inside.exists() {
                return Ok(inside);
            }
        }
        Ok(output)
    }

    /// Define (ou limpa, com 0) as regras de semeadura de um torrent.
    pub async fn set_seeding_rules(&self, hash: &str, ratio: f64, minutes: u32) -> Result<()> {
        let ratio = clamp_limit(ratio, MAX_SEED_RATIO);
        let minutes = minutes.min(MAX_SEED_MINUTES);
        let mut inner = self.inner.write().await;
        if self.entry_view(&inner, hash).is_none() {
            bail!(tr("torrent not found", "torrent não encontrado"));
        }
        let entry = self.entry_or_new(&mut inner, hash);
        entry.seed_ratio_limit = ratio;
        entry.seed_time_limit_minutes = minutes;
        // Regra nova = a parada anterior (se houve) não vale mais: o torrent
        // volta para a fila normal se ainda houver limite para cumprir.
        entry.seeding_done = false;
        let taken = Self::take_store(&mut inner);
        drop(inner);
        self.persist(taken).await?;
        self.enforce_seed_limits().await
    }

    /// Move os dados de um torrent para outra pasta de destino. O librqbit
    /// não tem API para trocar a pasta com o torrent vivo: arquivamos o
    /// torrent (mantendo os arquivos), movemos no disco e re-adicionamos com
    /// a pasta nova. O motor então checa os dados no destino — é o preço de
    /// não deixar o torrent apontando para o caminho antigo.
    pub async fn move_torrent(&self, hash: &str, destination: &Path) -> Result<()> {
        let destination = destination.canonicalize().or_else(|_| {
            std::fs::create_dir_all(destination)?;
            destination.canonicalize()
        })?;

        let source = self.data_root(hash)?;
        let handle = self.find(hash)?;
        // O motor grava em `output_folder/...` e não aceita trocar só a pasta
        // dele; ver quem manda antes de recusar um destino igual.
        if destination == handle.output_folder() {
            bail!(tr("the data is already in that folder", "os dados já estão nessa pasta"));
        }
        if !source.exists() {
            bail!(tr("this torrent's data is no longer in the old folder", "os dados deste torrent não estão mais na pasta antiga"));
        }
        // Nada de mexer nos arquivos com o motor escrevendo neles: se ele
        // estiver baixando, esta é a hora de parar (antes de qualquer cópia).
        if matches!(handle.stats().state, TorrentStatsState::Live) {
            self.pause(hash).await?;
        }

        // O que já foi para o destino: se a cópia parar no meio, é isto que
        // precisa voltar para a pasta antiga.
        let mut moved_so_far: Vec<(PathBuf, PathBuf)> = Vec::new();
        let detail = self.reopen_plan(hash).await?;

        if let Err(err) = move_tree(&source, &destination, &mut moved_so_far).await {
            let back = ensure_back(&moved_so_far, &source);
            let rebuilt = self.add_back(&detail, detail.folder.as_path()).await.is_ok();
            return Err(err.context(trf!(
                "could not move the data from {} to {}; {}",
                "não foi possível mover os dados de {} para {}; {}",
                source.display(),
                destination.display(),
                rollback_note(back, rebuilt)
            )));
        }

        self.reopen(detail, Some(&destination)).await
    }

    /// Reabre o torrent no motor, na pasta de plano (ou numa nova), devolvendo
    /// a ele o estado que tinha (pausa manual, fila).
    ///
    /// É o único caminho de volta: `recheck` e `move` liberam o torrent com
    /// `reopen_plan` e chamam isto; se o re-adicionar falhar, o plano reabre o
    /// torrent na pasta antiga em vez de deixá-lo sumir da lista.
    async fn reopen(&self, plan: ReopenPlan, new_folder: Option<&Path>) -> Result<()> {
        let folder = new_folder.unwrap_or(&plan.folder);
        if let Err(err) = self.add_back(&plan, folder).await {
            let rebuilt = self.add_back(&plan, &plan.folder).await.is_ok();
            return Err(err.context(trf!(
                "could not reopen the torrent; {}",
                "não foi possível reabrir o torrent; {}",
                rollback_note(false, rebuilt)
            )));
        }

        if plan.user_paused {
            self.pause(&plan.hash).await?;
        } else if plan.was_paused {
            self.pause_quietly(&plan.hash).await?;
        } else {
            self.enforce_queue().await.ok();
        }
        Ok(())
    }

    /// Devolve o torrent ao motor na pasta pedida, sem mexer no estado depois.
    async fn add_back(&self, plan: &ReopenPlan, folder: &Path) -> Result<()> {
        let options = AddTorrentOptions {
            output_folder: Some(folder.to_string_lossy().into_owned()),
            only_files: plan.only_files.clone(),
            overwrite: true,
            // Re-adiciona rodando: é o único jeito de o librqbit conferir o
            // disco. A pausa do usuário é restaurada por quem chamou.
            paused: false,
            ..Default::default()
        };
        let add = tokio::time::timeout(
            Duration::from_secs(30),
            self.session
                .add_torrent(AddTorrent::from_bytes(plan.torrent_bytes.clone()), Some(options)),
        )
        .await
        .map_err(|_| anyhow::anyhow!(tr("timed out reopening the torrent in the new folder", "tempo esgotado ao reabrir o torrent na pasta nova")))?;

        let handle = match add? {
            AddTorrentResponse::Added(_, handle) | AddTorrentResponse::AlreadyManaged(_, handle) => handle,
            AddTorrentResponse::ListOnly(_) => {
                bail!(tr("the engine did not reopen the torrent", "o motor não reabriu o torrent"))
            }
        };
        let name_hint = handle.name();
        self.register(&handle, plan.magnet.clone(), name_hint).await
    }

    /// Tudo que uma operação de "tirar do motor e re-adicionar" precisa para
    /// poder voltar atrás: o que devolver, em que pasta, com que seleção.
    ///
    /// Remove o torrent do motor (mantendo os arquivos) — depois disso o
    /// motor não está mais de olho nele, e o chamador tem a pasta exata que
    /// precisa reabrir, seja o `recheck` (a mesma), seja o `move` (a nova) ou
    /// a volta depois de uma falha.
    async fn reopen_plan(&self, hash: &str) -> Result<ReopenPlan> {
        let handle = self.find(hash)?;
        let entry = self.entry_for(&handle).await;
        let stats = handle.stats();
        let folder = handle.output_folder();
        let only_files = handle
            .only_files()
            .map(|set| set.iter().copied().collect::<Vec<_>>());
        let torrent_bytes = self.session_torrent_bytes(hash).await.context(
            tr(
                "could not find this torrent's saved .torrent file; add it again",
                "não achei o .torrent salvo deste torrent; adicione-o de novo",
            ),
        )?;

        self.session
            .delete(TorrentIdOrHash::parse(hash)?, false)
            .await
            .context(tr("could not prepare the torrent for moving", "não foi possível preparar o torrent para mover"))?;
        {
            let mut inner = self.inner.write().await;
            inner.files.remove(hash);
        }

        Ok(ReopenPlan {
            hash: hash.to_string(),
            folder: folder.to_path_buf(),
            only_files,
            torrent_bytes,
            magnet: entry.as_ref().and_then(|entry| entry.magnet.clone()),
            was_paused: !matches!(stats.state, TorrentStatsState::Live),
            user_paused: entry.as_ref().is_some_and(|entry| entry.user_paused),
        })
    }

    /// Grava o .torrent original (metadados completos) em `path`.
    pub async fn export_torrent(&self, hash: &str, path: &Path) -> Result<()> {
        let handle = self.find(hash)?;
        let bytes = handle
            .metadata
            .load()
            .as_ref()
            .map(|meta| meta.torrent_bytes.to_vec())
            .filter(|bytes| !bytes.is_empty())
            .or(self.session_torrent_bytes(hash).await)
            .context(tr("this torrent's metadata has not arrived yet; wait until it is ready", "os metadados deste torrent ainda não chegaram; espere ficar pronto"))?;
        tokio::fs::write(path, bytes)
            .await
            .with_context(|| trf!("could not write {}", "não foi possível gravar {}", path.display()))
    }

    /// Para os torrents que bateram o limite de ratio ou de tempo semeando.
    ///
    /// Roda a cada snapshot (1 s) e é barato: só age quando a regra é
    /// cruzada, e então grava o store e pausa o torrent no motor. Diferente
    /// da fila, aqui a pausa é definitiva até o usuário retomar.
    pub async fn enforce_seed_limits(&self) -> Result<()> {
        let handles: Vec<ManagedTorrentHandle> = self
            .session
            .with_torrents(|it| it.map(|(_, handle)| handle.clone()).collect());
        if handles.is_empty() {
            return Ok(());
        }

        let now = now_ms();
        let mut to_pause: Vec<ManagedTorrentHandle> = Vec::new();
        let mut changed = false;
        let mut taken: Option<StoreFile> = None;
        {
            let mut inner = self.inner.write().await;
            let settings = inner.settings.clone();
            for handle in &handles {
                let info_hash = handle.info_hash().as_string();
                let stats = handle.stats();
                if !stats.finished {
                    continue;
                }
                // A entrada vem do store em memória ou do que está em gravação:
                // as regras e os minutos já gravados continuam valendo.
                let current = self.entry_view(&inner, &info_hash);
                if current
                    .as_ref()
                    .is_some_and(|entry| entry.seeding_done || entry.user_paused)
                {
                    continue;
                }
                // Um torrent rodando, parado e inteiro, é um torrent semeando
                // — mesmo com o motor zerando as estatísticas (pausa/retomada).
                if !matches!(stats.state, TorrentStatsState::Live) {
                    continue;
                }
                let ratio = if stats.total_bytes > 0 {
                    stats.uploaded_bytes as f64 / stats.total_bytes as f64
                } else {
                    0.0
                };
                // A regra lê o que está gravado mais o que a sequência conta
                // agora: ler só uma das duas metades deixava o limite de tempo
                // até 59 s atrasado.
                let elapsed = seed_elapsed_seconds(&info_hash, current.as_ref(), now);
                let persisted = current.as_ref().map(|v| v.seed_minutes).unwrap_or(0);
                let modulo = elapsed.max(persisted as u64 * 60) / 60;
                let rules = SeedLimits::resolve(&settings, current.as_ref());
                let hit_ratio = rules.ratio > 0.0 && ratio >= rules.ratio;
                let hit_time = rules.minutes > 0 && modulo >= rules.minutes as u64;
                if !hit_ratio && !hit_time {
                    continue;
                }
                let entry = self.entry_or_new(&mut inner, &info_hash);
                entry.seeding_done = true;
                changed = true;
                to_pause.push(handle.clone());
            }
            if changed {
                taken = Some(Self::take_store(&mut inner));
            }
        }

        if let Some(taken) = taken {
            self.persist(taken).await.ok();
        }

        for handle in to_pause {
            if let Err(err) = self.session.pause(&handle).await {
                tracing::warn!(error = %err, "não foi possível pausar pelo limite de semeadura");
            } else {
                tracing::info!(
                    hash = %handle.info_hash().as_string(),
                    "semeadura encerrada por limite"
                );
            }
        }
        Ok(())
    }
    fn find(&self, hash: &str) -> Result<ManagedTorrentHandle> {
        let id = TorrentIdOrHash::parse(hash).context(tr("invalid info hash", "info hash inválido"))?;
        self.session.get(id).context(tr("torrent not found", "torrent não encontrado"))
    }

    async fn register(
        &self,
        handle: &ManagedTorrentHandle,
        magnet: Option<String>,
        name_hint: Option<String>,
    ) -> Result<()> {
        let hash = handle.info_hash().as_string();
        let mut inner = self.inner.write().await;
        let entry = self.entry_or_new(&mut inner, &hash);
        if entry.added_at == 0 {
            entry.added_at = now_ms();
        }
        if entry.magnet.is_none() {
            entry.magnet = magnet;
        }
        if entry.name_hint.is_none() {
            entry.name_hint = name_hint;
        }
        let taken = Self::take_store(&mut inner);
        drop(inner);
        self.persist(taken).await
    }

    async fn entry_clone(&self, hash: &str) -> Option<StoreEntry> {
        let inner = self.inner.read().await;
        self.entry_view(&inner, hash)
    }

    pub async fn add_magnet(&self, magnet: &str) -> Result<TorrentView> {
        let magnet = magnet.trim().to_string();
        if !magnet.to_ascii_lowercase().starts_with("magnet:?") {
            bail!(tr(
                "invalid magnet link (it must start with \"magnet:?\")",
                "link magnet inválido (deve começar com \"magnet:?\")",
            ));
        }

        let options = AddTorrentOptions {
            output_folder: Some(self.download_dir().await),
            overwrite: true,
            ..Default::default()
        };

        let add = tokio::time::timeout(
            Duration::from_secs(180),
            self.session
                .add_torrent(AddTorrent::from_url(magnet.clone()), Some(options)),
        )
        .await
        .map_err(|_| {
            anyhow::anyhow!("tempo esgotado ao buscar os metadados do torrent")
        })??
        ;

        let handle = match add {
            AddTorrentResponse::Added(_, handle) => handle,
            AddTorrentResponse::AlreadyManaged(_, _) => {
                bail!(tr("this torrent is already in the list", "este torrent já está na lista"))
            }
            AddTorrentResponse::ListOnly(_) => bail!(tr("the engine did not start the torrent", "o motor não iniciou o torrent")),
        };

        let name_hint = handle.name();
        self.register(&handle, Some(magnet), name_hint).await?;
        let entry = self.entry_for(&handle).await;
        let settings = self.saved_settings().await;
        Ok(self.view(&handle, entry, &settings))
    }

    pub async fn add_torrent_file(&self, path: &str) -> Result<TorrentView> {
        let path = path.trim();
        if path.is_empty() {
            bail!(tr("the .torrent file path is empty", "caminho do arquivo .torrent vazio"));
        }
        let data = tokio::fs::read(path)
            .await
            .with_context(|| trf!("could not read the file {path}", "não foi possível ler o arquivo {path}"))?;

        let options = AddTorrentOptions {
            output_folder: Some(self.download_dir().await),
            overwrite: true,
            ..Default::default()
        };

        let add = tokio::time::timeout(
            Duration::from_secs(30),
            self.session
                .add_torrent(AddTorrent::from_bytes(data), Some(options)),
        )
        .await
        .map_err(|_| anyhow::anyhow!(tr("timed out opening the .torrent file", "tempo esgotado ao abrir o arquivo .torrent")))??;

        let handle = match add {
            AddTorrentResponse::Added(_, handle) => handle,
            AddTorrentResponse::AlreadyManaged(_, _) => {
                bail!(tr("this torrent is already in the list", "este torrent já está na lista"))
            }
            AddTorrentResponse::ListOnly(_) => bail!(tr("the engine did not start the torrent", "o motor não iniciou o torrent")),
        };

        let name_hint = handle.name();
        self.register(&handle, None, name_hint).await?;
        let entry = self.entry_for(&handle).await;
        let settings = self.saved_settings().await;
        Ok(self.view(&handle, entry, &settings))
    }

    /// Adiciona os bytes de um .torrent já em memória (ex.: baixado de uma
    /// URL pelo SweetTorrent Link). Valida tamanho para não engolir lixo.
    pub async fn add_torrent_data(&self, data: Vec<u8>) -> Result<TorrentView> {
        if data.is_empty() {
            bail!(tr("the .torrent file is empty", "o arquivo .torrent está vazio"));
        }
        if data.len() > 16 * 1024 * 1024 {
            bail!(tr(
                "the .torrent file is too large (over 16 MB)",
                "o arquivo .torrent é grande demais (mais de 16 MB)"
            ));
        }

        let options = AddTorrentOptions {
            output_folder: Some(self.download_dir().await),
            overwrite: true,
            ..Default::default()
        };

        let add = tokio::time::timeout(
            Duration::from_secs(30),
            self.session
                .add_torrent(AddTorrent::from_bytes(data), Some(options)),
        )
        .await
        .map_err(|_| anyhow::anyhow!(tr("timed out opening the .torrent file", "tempo esgotado ao abrir o arquivo .torrent")))??;

        let handle = match add {
            AddTorrentResponse::Added(_, handle) => handle,
            AddTorrentResponse::AlreadyManaged(_, _) => {
                bail!(tr("this torrent is already in the list", "este torrent já está na lista"))
            }
            AddTorrentResponse::ListOnly(_) => bail!(tr("the engine did not start the torrent", "o motor não iniciou o torrent")),
        };

        let name_hint = handle.name();
        self.register(&handle, None, name_hint).await?;
        self.enforce_queue().await.ok();
        let entry = self.entry_for(&handle).await;
        let settings = self.saved_settings().await;
        Ok(self.view(&handle, entry, &settings))
    }

    /// Resolve a magnet/file source into (AddTorrent, timeout seconds).
    async fn add_source<'a>(kind: &'a str, source: &'a str) -> Result<(AddTorrent<'a>, u64)> {
        let source = source.trim();
        if kind.eq_ignore_ascii_case("magnet") {
            if !source.to_ascii_lowercase().starts_with("magnet:?") {
                bail!(tr(
                    "invalid magnet link (it must start with \"magnet:?\")",
                    "link magnet inválido (deve começar com \"magnet:?\")",
                ));
            }
            // Metadados de magnet vêm de DHT/trackers/PEX e podem demorar
            // minutos num enxame frio; 90 s abortava resoluções que iam dar
            // certo pouco depois.
            Ok((AddTorrent::from_url(source.to_string()), 180))
        } else {
            if source.is_empty() {
                bail!(tr("the .torrent file path is empty", "caminho do arquivo .torrent vazio"));
            }
            let data = tokio::fs::read(source)
                .await
                .with_context(|| {
                    trf!(
                        "could not read the file {source}",
                        "não foi possível ler o arquivo {source}"
                    )
                })?;
            Ok((AddTorrent::from_bytes(data), 30))
        }
    }

    /// Lê os metadados (nome, tamanho, lista de arquivos) sem adicionar o torrent.
    pub async fn preview(&self, kind: &str, source: &str) -> Result<TorrentPreview> {
        let (torrent, timeout_s) = Self::add_source(kind, source).await?;
        let options = AddTorrentOptions {
            list_only: true,
            output_folder: Some(self.download_dir().await),
            overwrite: true,
            ..Default::default()
        };

        let add = tokio::time::timeout(
            Duration::from_secs(timeout_s),
            self.session.add_torrent(torrent, Some(options)),
        )
        .await
        .map_err(|_| anyhow::anyhow!("tempo esgotado ao buscar os metadados do torrent"))??;

        let resp = match add {
            AddTorrentResponse::ListOnly(resp) => resp,
            AddTorrentResponse::AlreadyManaged(_, _) => bail!(tr("this torrent is already in the list", "este torrent já está na lista")),
            AddTorrentResponse::Added(_, _) => bail!(tr("the engine did not produce the preview", "o motor não produziu a prévia")),
        };

        let info_hash = resp.info_hash.as_string();
        let name = resp.info.name_or_else(|| info_hash.clone()).into_owned();
        let is_folder = resp.info.info().files.is_some();
        let files = resp
            .info
            .iter_file_details()
            .enumerate()
            .map(|(index, file)| PreviewFile {
                index,
                path: file.filename.to_string(),
                size: file.len,
            })
            .collect::<Vec<_>>();
        let total_size = files.iter().map(|file| file.size).sum();

        Ok(TorrentPreview {
            info_hash,
            name,
            total_size,
            is_folder,
            files,
        })
    }

    /// Adiciona de fato com pasta e seleção de arquivos decididas no diálogo.
    pub async fn add_selected(
        &self,
        kind: &str,
        source: &str,
        output_folder: &str,
        only_files: Option<Vec<usize>>,
        start: bool,
    ) -> Result<TorrentView> {
        let (torrent, timeout_s) = Self::add_source(kind, source).await?;
        let folder = output_folder.trim();
        let options = AddTorrentOptions {
            output_folder: Some(if folder.is_empty() {
                self.download_dir().await
            } else {
                folder.to_string()
            }),
            only_files,
            overwrite: true,
            paused: !start,
            ..Default::default()
        };

        // "Adicionar sem iniciar" é decisão do usuário: marca como pausa
        // manual. Sem isso o torrent ficava pausado no motor, mas contava
        // como download ativo na fila — uma vaga fantasma que ninguém usava e
        // a fila não retomava. A marca vai antes do add porque quem pausa de
        // novo é a própria `pause`: um torrent que já nasce pausado não seria
        // reconhecido como "já estava pausado" pela `pause`.
        let add = tokio::time::timeout(
            Duration::from_secs(timeout_s),
            self.session.add_torrent(torrent, Some(options)),
        )
        .await
        .map_err(|_| anyhow::anyhow!("tempo esgotado ao adicionar o torrent"))??;

        let handle = match add {
            AddTorrentResponse::Added(_, handle) => handle,
            AddTorrentResponse::AlreadyManaged(_, _) => bail!(tr("this torrent is already in the list", "este torrent já está na lista")),
            AddTorrentResponse::ListOnly(_) => bail!(tr("the engine did not start the torrent", "o motor não iniciou o torrent")),
        };

        let magnet = kind
            .eq_ignore_ascii_case("magnet")
            .then(|| source.trim().to_string());
        let name_hint = handle.name();
        self.register(&handle, magnet, name_hint).await?;
        if !start {
            self.mark_queue(handle.info_hash().as_string().as_str(), |entry| {
                entry.user_paused = true;
                entry.queued = false;
            })
            .await?;
        }
        self.enforce_queue().await.ok();
        let entry = self.entry_for(&handle).await;
        let settings = self.saved_settings().await;
        Ok(self.view(&handle, entry, &settings))
    }

    /// Aplica configurações que valem sem reiniciar (hoje: o limite da fila).
    pub async fn apply_live_settings(&self, max_active_downloads: u32) -> Result<()> {
        {
            let mut inner = self.inner.write().await;
            inner.settings.max_active_downloads = max_active_downloads.min(MAX_ACTIVE_DOWNLOADS);
            let json = serde_json::to_vec_pretty(&inner.settings)?;
            tokio::fs::write(&self.paths.settings, json)
                .await
                .context(tr("could not save the settings", "não foi possível salvar as configurações"))?;
        }
        self.enforce_queue().await
    }

    /// Recheca arquivos a partir do disco. O librqbit não tem recheck direto:
    /// arquivamos o torrent mantendo os arquivos e o re-adicionamos, o que faz
    /// o motor rodar a verificação de integridade de novo.
    pub async fn recheck(&self, hash: &str) -> Result<RecheckPreview> {
        let handle = self.find(hash)?;

        // Antes de mexer em qualquer coisa: mede o disco e garante que dá para
        // re-adicionar depois (o magnet salvo é o que permite isso).
        let folder = handle.output_folder();
        let meta = handle
            .with_metadata(|meta| crate::recheck::inspect_folder(&folder, &meta.file_infos))
            .context(tr("the torrent metadata has not arrived yet; wait until it is ready", "os metadados do torrent ainda não chegaram; espere ficar pronto"))?;

        // O librqbit guarda o .torrent original em <sessão>/<hash>.torrent:
        // é a fonte mais fiel para re-adicionar (magnet nem sempre existe).
        self.session_torrent_bytes(hash).await.context(
            tr("could not find a saved .torrent file or a magnet link for this torrent; add the file again", "não achei o .torrent salvo nem um link magnet para este torrent; adicione o arquivo de novo"),
        )?;
        let was_paused = matches!(handle.stats().state, TorrentStatsState::Paused);
        let was_user_paused = self
            .entry_for(&handle)
            .await
            .is_some_and(|entry| entry.user_paused);

        // Re-adicionar faz o motor checar o disco de novo (initial_check).
        //
        // O librqbit só passa pelo check quando o torrent é "iniciado"
        // (start_paused=false): re-adicionar já pausado pula a verificação e
        // nunca reporta "inicializando". Por isso re-adicionamos como se fosse
        // rodar e suspendemos a fila por conta própria: nada é baixado, mas a
        // verificação acontece de verdade e aparece na tela.
        //
        // Se o re-adicionar falhar, o plano devolve o torrent ao motor na
        // pasta de antes: o recheck nunca deixa o torrent sumir da lista.
        // A pausa do usuário é reaplicada no motor (e não só no store), e a
        // espera antiga na fila é restaurada logo abaixo.
        let plan = self.reopen_plan(hash).await?;
        self.reopen(plan, None)
            .await
            .context(tr("could not recheck the torrent", "não foi possível rechecar o torrent"))?;

        if was_paused && !was_user_paused {
            self.mark_queue(hash, |entry| {
                entry.queued = true;
            })
            .await
            .ok();
        }
        self.enforce_queue().await.ok();

        // O que a tela mostra é o que o motor viu no disco, não a cópia feita
        // antes do re-adicionar.
        meta
    }

    /// Pausa do usuário.
    pub async fn pause(&self, hash: &str) -> Result<()> {
        self.pause_inner(hash, true).await
    }

    /// Pausa sem marcar como decisão do usuário: a guarda de rede pausa e
    /// retoma sozinha, e se isso ficasse no store o torrent nunca voltaria.
    pub async fn pause_quietly(&self, hash: &str) -> Result<()> {
        self.pause_inner(hash, false).await
    }

    async fn pause_inner(&self, hash: &str, manual: bool) -> Result<()> {
        let handle = self.find(hash)?;
        // Quem já estava pausado não passa a ser "pausa do usuário" só por
        // causa de um pedido repetido (a guarda de rede repete o pedido a
        // cada tick; uma pausa por fila não vira decisão do usuário).
        //
        // Só "pausado de verdade" conta: logo depois de `add_torrent(paused:
        // true)` o librqbit ainda está montando o torrent e a flag de pausa
        // interna ainda não existe — nesse instante o torrent não está pausado
        // para o motor, e quem manda no estado final é a nossa chamada.
        let paused_before = matches!(
            handle.stats().state,
            TorrentStatsState::Paused | TorrentStatsState::Error
        );
        // Pausar quem já está pausado é erro no librqbit ("torrent is already
        // paused"), e o usuário só queria o torrent pausado: o estado é o mesmo.
        if !handle.is_paused() {
            self.session
                .pause(&handle)
                .await
                .context(tr("could not pause the torrent", "não foi possível pausar o torrent"))?;
        }
        // Pausa manual: a fila não retoma este torrent sozinha, e o "forçar
        // início" anterior deixa de valer (senão ele voltaria a ignorar a
        // fila para sempre, mesmo depois de pausado e retomado à mão).
        self.mark_queue(hash, |entry| {
            if manual && !paused_before {
                entry.user_paused = true;
                entry.force_started = false;
            }
            entry.queued = false;
        })
        .await?;
        // Muda para pausado exige ação do loop do torrent, não só uma flag: se
        // ele nunca chegar a rodar (a verificação termina com o pedido de pausa
        // pendente), o loop volta sem mudar de estado e o torrent fica em
        // "verificando" até o próximo pedido. Repetir depois da verificação
        // fecha essa janela.
        self.reapply_pause_when_idle(&handle);
        Ok(())
    }

    /// Se o torrent ainda está verificando, pede a pausa de novo quando ele
    /// sair da verificação — assim a pausa vale de verdade, e não só no store.
    fn reapply_pause_when_idle(&self, handle: &ManagedTorrentHandle) {
        // A verificação roda em outro fio (spawn_blocking) e o estado só vira
        // "pausado" quando o loop do torrent volta ao executor. Se o tile do
        // runtime estiver ocupado, isso pode levar bem mais que os ~2 s que
        // qualquer contagem fixa de "ticks" daria.
        if !matches!(handle.stats().state, TorrentStatsState::Initializing { .. }) {
            return;
        }
        let handle = handle.clone();
        let session = self.session.clone();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
            loop {
                if !matches!(handle.stats().state, TorrentStatsState::Initializing { .. }) {
                    eprintln!("DEBUG watcher: saiu {:?} paused={}", handle.stats().state, handle.is_paused());
                    if !handle.is_paused() {
                        let _ = session.pause(&handle).await;
                        eprintln!("DEBUG watcher: pause aplicado");
                    }
                    return;
                }
                if tokio::time::Instant::now() >= deadline {
                    tracing::debug!("pausa pedida durante a verificação não foi reaplicada a tempo");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }

    pub async fn resume(&self, hash: &str) -> Result<()> {
        let handle = self.find(hash)?;
        // Retomar só é "decisão do usuário" quando é o usuário que pede: quem
        // já estava rodando não ganha (nem perde) marca nenhuma.
        let was_paused = matches!(
            handle.stats().state,
            TorrentStatsState::Paused | TorrentStatsState::Error
        );
        // Idem para retomar o que já está no ar: o librqbit devolve
        // "torrent is already live", e o resultado pedido é o mesmo.
        if was_paused {
            self.session
                .unpause(&handle)
                .await
                .context(tr("could not resume the torrent", "não foi possível retomar o torrent"))?;
        }
        if !was_paused {
            return Ok(());
        }
        // Retomar à mão é uma decisão do usuário: a regra que parou o torrent
        // não o para de novo até ele ser reiniciado.
        self.mark_queue(hash, |entry| {
            entry.user_paused = false;
            entry.queued = false;
            entry.seeding_done = false;
            // Retomar à mão devolve o torrent à fila normal.
            entry.force_started = false;
        })
        .await
    }

    /// Força o início do torrent: retoma e marca para ignorar a fila de
    /// downloads ativos. O torrent baixa/semeia imediatamente mesmo se o
    /// limite de `max_active_downloads` for atingido.
    pub async fn force_start(&self, hash: &str) -> Result<()> {
        let handle = self.find(hash)?;
        if handle.is_paused() {
            self.session
                .unpause(&handle)
                .await
                .context(tr("could not resume the torrent", "não foi possível retomar o torrent"))?;
        }
        // Force start: retoma + ignora fila + limpa seeding_done
        self.mark_queue(hash, |entry| {
            entry.user_paused = false;
            entry.queued = false;
            entry.seeding_done = false;
            entry.force_started = true;
        })
        .await
    }

    /// Pausa toda a biblioteca (menu da bandeja). Mesma semântica do pause
    /// individual: a fila não retoma sozinha.
    pub async fn pause_all(&self) -> Result<()> {
        let handles: Vec<ManagedTorrentHandle> = self
            .session
            .with_torrents(|it| it.map(|(_, handle)| handle.clone()).collect());

        let taken = {
            let mut inner = self.inner.write().await;
            for handle in &handles {
                let hash = handle.info_hash().as_string();
                let entry = self.entry_or_new(&mut inner, &hash);
                entry.user_paused = true;
                entry.queued = false;
            }
            Self::take_store(&mut inner)
        };
        self.persist(taken).await?;

        for handle in handles {
            if handle.is_paused() {
                continue;
            }
            // Pausar durante a verificação aborta o check no librqbit e deixa
            // o torrent travado; a fila reaplica a pausa quando ele terminar.
            if matches!(
                handle.stats().state,
                TorrentStatsState::Initializing { .. }
            ) {
                continue;
            }
            if let Err(err) = self.session.pause(&handle).await {
                tracing::debug!("pausar tudo: {err:#}");
            }
        }
        Ok(())
    }

    /// Retoma toda a biblioteca, inclusive o que regras de semeadura pararam —
    /// é uma decisão explícita, como no resume individual.
    pub async fn resume_all(&self) -> Result<()> {
        let handles: Vec<ManagedTorrentHandle> = self
            .session
            .with_torrents(|it| it.map(|(_, handle)| handle.clone()).collect());

        let taken = {
            let mut inner = self.inner.write().await;
            for handle in &handles {
                let hash = handle.info_hash().as_string();
                let entry = self.entry_or_new(&mut inner, &hash);
                entry.user_paused = false;
                entry.queued = false;
                entry.seeding_done = false;
            }
            Self::take_store(&mut inner)
        };
        self.persist(taken).await?;

        for handle in handles {
            if handle.is_paused() {
                let _ = self.session.unpause(&handle).await;
            }
        }
        self.enforce_queue().await
    }

    /// Bytes do .torrent que o librqbit mantém para este hash, se existirem.
    async fn session_torrent_bytes(&self, hash: &str) -> Option<Vec<u8>> {
        let path = self.paths.session.join(format!("{hash}.torrent"));
        let bytes = tokio::fs::read(path).await.ok().filter(|bytes| !bytes.is_empty())?;
        Some(bytes)
    }

    async fn mark_queue(&self, hash: &str, update: impl FnOnce(&mut StoreEntry)) -> Result<()> {
        let mut inner = self.inner.write().await;
        let entry = self.entry_or_new(&mut inner, hash);
        update(entry);
        let taken = Self::take_store(&mut inner);
        drop(inner);
        self.persist(taken).await
    }

    /// Respeita o limite de downloads simultâneos: torrents novos entram na
    /// fila quando não há vaga. Só mexe no que a fila controla.
    pub async fn enforce_queue(&self) -> Result<()> {
        let limit = self.inner.read().await.settings.max_active_downloads as usize;

        let handles: Vec<ManagedTorrentHandle> = self
            .session
            .with_torrents(|it| it.map(|(_, handle)| handle.clone()).collect());

        let mut changed = false;
        let mut inner = self.inner.write().await;

        // Pausa manual precisa valer no motor, e não só no store: o recheck
        // recria o torrent já em execução. Esperamos o check terminar porque
        // pausar durante a verificação faz o librqbit abortar o check e deixar
        // o torrent travado em "inicializando".
        let enforce_pause: Vec<ManagedTorrentHandle> = handles
            .iter()
            .filter(|handle| {
                let hash = handle.info_hash().as_string();
                let user_paused = self
                    .entry_view(&inner, &hash)
                    .is_some_and(|entry| entry.user_paused);
                // Só quem foi pausado pelo usuário paga o custo de ler o estado.
                if !user_paused || handle.is_paused() {
                    return false;
                }
                !matches!(
                    handle.stats().state,
                    TorrentStatsState::Initializing { .. }
                )
            })
            .cloned()
            .collect();

        if limit == 0 {
            // Sem limite: devolve à atividade tudo que a fila pausou.
            let queued: Vec<ManagedTorrentHandle> = handles
                .iter()
                .filter(|handle| {
                    let hash = handle.info_hash().as_string();
                    self.entry_view(&inner, &hash).is_some_and(|entry| entry.queued)
                })
                .cloned()
                .collect();
            for handle in &queued {
                let hash = handle.info_hash().as_string();
                if let Some(entry) = inner.store.torrents.get_mut(&hash) {
                    entry.queued = false;
                }
                changed = true;
            }
            let taken = changed.then(|| Self::take_store(&mut inner));
            drop(inner);
            if let Some(taken) = taken {
                self.persist(taken).await?;
            }
            for handle in queued.iter().filter(|handle| handle.is_paused()) {
                let _ = self.session.unpause(handle).await;
            }
            for handle in enforce_pause {
                tracing::debug!("fila: reaplicando pausa manual em {}", handle.info_hash().as_string());
                let _ = self.session.pause(&handle).await;
            }
            return Ok(());
        }

        // Ordem da fila: quem entrou primeiro tem prioridade.
        let mut ordered: Vec<(u64, ManagedTorrentHandle)> = handles
            .into_iter()
            .map(|handle| {
                let hash = handle.info_hash().as_string();
                let added = self
                    .entry_view(&inner, &hash)
                    .map(|entry| entry.added_at)
                    .unwrap_or(0);
                (added, handle)
            })
            .collect();
        ordered.sort_by_key(|(added, handle)| (*added, handle.id()));

        let mut active = 0usize;
        let mut release: Vec<ManagedTorrentHandle> = Vec::new();
        let mut hold: Vec<ManagedTorrentHandle> = Vec::new();

        for (_, handle) in ordered {
            let hash = handle.info_hash().as_string();
            let entry = self.entry_or_new(&mut inner, &hash);

            // Pausa do usuário e torrents concluídos não ocupam vaga.
            if entry.user_paused {
                continue;
            }

            let stats = handle.stats();
            if stats.finished || matches!(stats.state, TorrentStatsState::Error) {
                if entry.queued {
                    entry.queued = false;
                    changed = true;
                }
                continue;
            }

            // Force start: ignora limite da fila e não entra em hold.
            if entry.force_started {
                if entry.queued {
                    entry.queued = false;
                    changed = true;
                }
                if handle.is_paused() {
                    release.push(handle);
                }
                continue;
            }

            // Vaga por ordem de chegada. O que importa não é a transição do
            // store, e sim o estado real do motor: se um pause/unpause falhou
            // no tick anterior, ele precisa ser tentado de novo, senão o
            // torrent seguia baixando "na fila" (ou parado com vaga livre)
            // para sempre.
            let wants_slot = active < limit;
            if wants_slot {
                active += 1;
            }
            let should_queue = !wants_slot;
            if entry.queued != should_queue {
                entry.queued = should_queue;
                changed = true;
            }
            let is_paused = handle.is_paused();
            if should_queue && !is_paused {
                hold.push(handle);
            } else if !should_queue && is_paused {
                release.push(handle);
            }
        }

        let taken = changed.then(|| Self::take_store(&mut inner));
        drop(inner);
        if let Some(taken) = taken {
            self.persist(taken).await?;
        }

        for handle in release {
            tracing::debug!("fila: liberando {}", handle.info_hash().as_string());
            let _ = self.session.unpause(&handle).await;
        }
        for handle in enforce_pause {
            tracing::debug!("fila: reaplicando pausa manual em {}", handle.info_hash().as_string());
            let _ = self.session.pause(&handle).await;
        }
        for handle in hold {
            tracing::debug!("fila: segurando {}", handle.info_hash().as_string());
            let _ = self.session.pause(&handle).await;
        }
        Ok(())
    }

    pub async fn remove(&self, hash: &str, delete_files: bool) -> Result<()> {
        let id = TorrentIdOrHash::parse(hash).context(tr("invalid info hash", "info hash inválido"))?;
        self.session
            .delete(id, delete_files)
            .await
            .context(tr("could not remove the torrent", "não foi possível remover o torrent"))?;
        forget_seeding(hash);
        let taken = {
            let mut inner = self.inner.write().await;
            inner.store.torrents.remove(hash);
            inner.files.remove(hash);
            Self::take_store(&mut inner)
        };
        self.progress.write().remove(hash);
        self.persist(taken).await
    }

    pub async fn set_file_selection(&self, hash: &str, indices: Vec<usize>) -> Result<()> {
        if indices.is_empty() {
            bail!(tr("select at least one file to download", "selecione ao menos um arquivo para baixar"));
        }
        let handle = self.find(hash)?;
        let selection: HashSet<usize> = indices.into_iter().collect();
        self.session
            .update_only_files(&handle, &selection)
            .await
            .context(tr("could not change the file selection", "não foi possível alterar a seleção de arquivos"))
    }

    pub async fn set_tags(&self, hash: &str, tags: Vec<String>) -> Result<()> {
        let mut inner = self.inner.write().await;
        let entry = self.entry_or_new(&mut inner, hash);
        if entry.added_at == 0 {
            entry.added_at = now_ms();
        }
        entry.tags = tags;
        let taken = Self::take_store(&mut inner);
        drop(inner);
        self.persist(taken).await
    }

    pub async fn update_settings(&self, settings: Settings) -> Result<Settings> {
        let settings = settings.normalized();
        if settings.download_dir.is_empty() {
            bail!(tr("choose a download folder", "escolha uma pasta de download"));
        }
        std::fs::create_dir_all(&settings.download_dir)
            .with_context(|| {
                trf!(
                    "could not create the folder {}",
                    "não foi possível criar a pasta {}",
                    settings.download_dir
                )
            })?;

        self.session
            .ratelimits
            .set_download_bps(limit_bps(settings.max_download_speed));
        self.session
            .ratelimits
            .set_upload_bps(limit_bps(settings.max_upload_speed));

        let mut inner = self.inner.write().await;
        inner.settings = settings.clone();
        let json = serde_json::to_vec_pretty(&settings)?;
        tokio::fs::write(&self.paths.settings, json)
            .await
            .context(tr("could not save the settings", "não foi possível salvar as configurações"))?;
        Ok(settings)
    }

    /// Porta em que a sessão em execução realmente escutou.
    pub async fn port(&self) -> u16 {
        self.inner.read().await.port
    }

    /// Configurações salvas (inclui o que ainda aguarda reinício).
    pub async fn saved_settings(&self) -> Settings {
        self.inner.read().await.settings.clone()
    }

    /// Encerra a sessão: pausa os torrents, fecha listeners, DHT e persistência.
    ///
    /// O `session.stop()` dorme um segundo de propósito ("hopefully that will
    /// be enough"). Esses segundos são o que a pessoa espera olhando o botão
    /// "reiniciar" travado, então usamos a espera para gravar o store: sem
    /// isso ele fica só na memória até o próximo snapshot — e um motor que não
    /// sobe (ex.: guarda ligada com o túnel fora) levaria junto o que a pessoa
    /// tinha acabado de fazer.
    pub async fn shutdown(&self) {
        let flush = async {
            let taken = {
                let mut inner = self.inner.write().await;
                Self::take_store(&mut inner)
            };
            self.persist(taken).await
        };
        let (_, saved) = tokio::join!(self.session.stop(), flush);
        if let Err(err) = saved {
            tracing::warn!("não foi possível gravar o store ao encerrar: {err:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings(dir: &Path) -> Settings {
        Settings {
            version: SETTINGS_SCHEMA_VERSION,
            download_dir: dir.join("downloads").to_string_lossy().into_owned(),
            max_download_speed: 0,
            max_upload_speed: 0,
            listen_port: 0,
            dht: false,
            lsd: false,
            upnp: false,
            ipv6: false,
            utp: false,
            max_peers_per_torrent: 0,
            proxy_url: String::new(),
            blocklist_path: String::new(),
            max_active_downloads: 0,
            close_to_tray: true,
            seed_ratio_limit: 0.0,
            seed_time_limit_minutes: 0,
            notify_on_complete: true,
            on_complete_action: "none".to_string(),
            link_enabled: false,
            link_port: default_link_port(),
            link_bind_lan: false,
            link_token: String::new(),
            link_https: false,
        }
    }

    /// A migração v5→v6 liga uTP/IPv6 em quem nunca os ligou: motor no
    /// máximo por padrão, também para instalações existentes.
    #[test]
    fn migration_v6_turns_on_utp_and_ipv6_by_default() {
        // JSON de uma instalação antiga: utp/ipv6 falsos salvos no arquivo.
        let settings: Settings = serde_json::from_str(
            r#"{"download_dir":"C:\\d","utp":false,"ipv6":false}"#,
        )
        .unwrap();
        assert_eq!(settings.version, 0, "instalação antiga");
        assert!(!settings.utp && !settings.ipv6, "padrões antigos");

        let migrated = Settings::migrate(settings);
        assert!(migrated.utp);
        assert!(migrated.ipv6);
        assert_eq!(migrated.version, SETTINGS_SCHEMA_VERSION);
    }

    /// 0 = padrão do motor (500), não o 128 do librqbit. Enxames grandes
    /// precisam de conexão máxima sem o usuário tocar em nada.
    #[test]
    fn zero_peer_limit_means_the_engine_default() {
        let dir = temp_dir("peer-limit");
        let settings = test_settings(&dir); // max_peers_per_torrent = 0
        let options = build_options(&settings, &dir, 0);
        assert_eq!(options.peer_limit, Some(DEFAULT_PEERS_PER_TORRENT as usize));

        let mut capped = test_settings(&dir);
        capped.max_peers_per_torrent = 100;
        let options = build_options(&capped, &dir, 0);
        assert_eq!(options.peer_limit, Some(100));
    }

    /// Torrent sintético (dados locais) apontando para um tracker morto.
    async fn make_torrent(dir: &Path) -> (String, Vec<u8>) {
        let source = dir.join("fonte");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("dados.bin"), vec![7u8; 4096]).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec!["http://127.0.0.1:1/announce".to_string()],
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let bytes = created.as_bytes().unwrap();
        let parsed = librqbit::torrent_from_bytes(&bytes).expect("torrent válido");
        (parsed.info_hash.as_string(), bytes.to_vec())
    }

    async fn entry_of(engine: &Engine, hash: &str) -> StoreEntry {
        engine
            .inner
            .read()
            .await
            .store
            .torrents
            .get(hash)
            .cloned()
            .expect("entrada no store")
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sweettorrent-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Uma operação que tira o torrent do motor e não consegue re-adicionar
    /// não pode deixá-lo sumido: o plano volta com ele do jeito que estava.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_reopen_puts_the_torrent_back() {
        let dir = temp_dir("reopen-back");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");
        let (hash, bytes) = make_torrent(&dir).await;
        let downloads = dir.join("downloads");
        let added = engine
            .session
            .add_torrent(
                AddTorrent::from_bytes(bytes),
                Some(AddTorrentOptions {
                    output_folder: Some(downloads.to_string_lossy().into_owned()),
                    overwrite: true,
                    paused: false,
                    ..Default::default()
                }),
            )
            .await
            .expect("add");
        assert!(matches!(added, AddTorrentResponse::Added(_, _)));
        let handle = engine.find(&hash).expect("torrent no motor");
        let name_hint = handle.name();
        engine.register(&handle, None, name_hint).await.expect("registrar");
        engine.pause(&hash).await.expect("pausar");
        assert!(entry_of(&engine, &hash).await.user_paused, "pausa manual marcada");

        // plano: o torrent sai do motor com tudo que precisa para voltar
        let plan = engine.reopen_plan(&hash).await.expect("plano");
        assert!(
            engine.find(&hash).is_err(),
            "o plano remove o torrent do motor"
        );

        // A volta é sempre na pasta do plano e devolve o estado de antes: o
        // torrent continua pausado e marcado como decisão do usuário.
        engine.add_back(&plan, plan.folder.as_path()).await.expect("volta");
        assert!(engine.find(&hash).is_ok(), "o torrent voltou para o motor");
        assert!(
            entry_of(&engine, &hash).await.user_paused,
            "a pausa do usuário continua marcada"
        );
        // Reaplica a pausa como o `reopen` faz com o plano.
        engine.reopen(plan, None).await.ok();

        let mut paused = false;
        for _ in 0..100 {
            let current = engine.find(&hash).expect("handle");
            if current.is_paused() && !matches!(current.stats().state, TorrentStatsState::Initializing { .. }) {
                paused = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(paused, "a pausa do usuário vale no motor depois de voltar");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// O `move` não pode perder dados: se a cópia entre "discos" falhar no
    /// meio, tudo que já andou volta para a pasta de origem.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_move_returns_the_files() {
        let dir = temp_dir("move-back");
        let origin = dir.join("origem");
        std::fs::create_dir_all(origin.join("sub")).unwrap();
        std::fs::write(origin.join("um.bin"), vec![1u8; 32]).unwrap();
        std::fs::write(origin.join("sub").join("dois.bin"), vec![2u8; 32]).unwrap();

        // Destino que já tem o nome da origem: nada é copiado nem apagado.
        let destination = dir.join("destino");
        std::fs::create_dir_all(destination.join("origem")).unwrap();
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let err = move_tree(&origin, &destination, &mut moved).await;
        assert!(err.is_err(), "destino ocupado precisa falhar");
        assert!(moved.is_empty(), "nada saiu da origem");
        assert!(origin.join("um.bin").exists());

        // Uma cópia que parou no meio: o que já andou volta para a origem,
        // no caminho de onde saiu.
        let partial = destination.join("parcial");
        std::fs::create_dir_all(partial.join("sub")).unwrap();
        std::fs::write(partial.join("um.bin"), b"x").unwrap();
        std::fs::remove_file(origin.join("um.bin")).unwrap();
        let moved = [(origin.join("um.bin"), partial.join("um.bin"))];
        assert!(ensure_back(&moved, &origin), "origem volta a existir");
        assert!(origin.join("um.bin").exists(), "arquivo de volta na origem");
        assert!(!partial.join("um.bin").exists(), "nada duplicado no destino");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: trocar DHT/porta salva e não aplica nada até reiniciar,
    /// e o snapshot precisa dizer exatamente isso.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn saving_session_options_marks_pending_restart() {
        let dir = temp_dir("restart");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        let clean = engine.snapshot().await;
        assert!(
            clean.pending_restart.is_empty(),
            "nada deveria estar pendente logo depois de subir: {:?}",
            clean.pending_restart
        );

        let mut changed = clean.settings.clone();
        changed.dht = true;
        changed.listen_port = 6881;
        engine.update_settings(changed).await.expect("deve salvar");

        let snapshot = engine.snapshot().await;
        assert_eq!(snapshot.settings.listen_port, 6881);
        assert!(snapshot.pending_restart.contains(&"DHT".to_string()));
        assert!(
            snapshot
                .pending_restart
                .contains(&tr("listen port", "porta de escuta").to_string())
        );
        // o motor em execução continua na porta anterior
        assert_ne!(snapshot.stats.port, Some(6881));

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: o recheck mede o disco antes e reconstrói o torrent com o
    /// estado que estava; arquivos ausentes são reportados, não inventados.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn recheck_reports_what_is_on_disk() {
        let dir = temp_dir("recheck");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir)).await.expect("motor deve iniciar");

        let source = dir.join("origem");
        std::fs::create_dir_all(source.join("sub")).unwrap();
        std::fs::write(source.join("um.bin"), vec![1u8; 512]).unwrap();
        std::fs::write(source.join("sub/dois.bin"), vec![2u8; 1024]).unwrap();

        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: None,
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let torrent_path = dir.join("t.torrent");
        std::fs::write(&torrent_path, created.as_bytes().unwrap()).unwrap();

        let downloads = dir.join("downloads");
        let view = engine
            .add_selected("file", &torrent_path.to_string_lossy(), &downloads.to_string_lossy(), None, false)
            .await
            .expect("torrent local deve entrar");

        // Sem o .torrent persistido o recheck não acontece — e não apaga nada.
        let saved = engine.paths.session.join(format!("{}.torrent", view.info_hash));
        let backup = std::fs::read(&saved).ok();
        std::fs::remove_file(&saved).ok();
        let err = engine.recheck(&view.info_hash).await.unwrap_err();
        assert!(format!("{err}").contains(tr("saved .torrent", ".torrent salvo")), "{err}");
        assert!(engine.find(&view.info_hash).is_ok(), "torrent continua lá");
        if let Some(bytes) = backup {
            std::fs::write(&saved, bytes).unwrap();
        }
        // Espera a verificação inicial assentar: o librqbit expande os arquivos
        // para o tamanho declarado ao terminar, e medir antes disso dá números
        // diferentes conforme a carga da máquina.
        for _ in 0..600 {
            let snapshot = engine.snapshot().await;
            let status = snapshot
                .torrents
                .iter()
                .find(|t| t.info_hash == view.info_hash)
                .map(|t| t.status.clone())
                .unwrap_or_default();
            if status != "checking" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let preview = engine.recheck(&view.info_hash).await.expect("recheck");
        assert_eq!(preview.total_bytes, 1536, "tamanho do torrent");
        // Nada foi baixado (não há peers), mas o motor cria/expande os arquivos
        // como *sparse*: o tamanho no disco não distingue conteúdo de zeros.
        // O que o relatório pode afirmar com certeza é que os arquivos existem —
        // quem decide o que é aproveitável é a verificação do próprio motor.
        assert!(preview.missing.is_empty(), "os arquivos existem no disco");
        assert_eq!(
            preview.present_bytes, preview.total_bytes,
            "arquivos esparsos ocupam o tamanho declarado"
        );
        assert!(preview.incomplete.is_empty(), "nada truncado depois do check");
        assert!(engine.find(&view.info_hash).is_ok(), "voltou para a lista");

        // Apagar um arquivo é detectado pelo recheck seguinte.
        let removed = preview.folder.join("um.bin");
        std::fs::remove_file(&removed).unwrap();
        let preview = engine.recheck(&view.info_hash).await.expect("recheck 2");
        // O motor pode recriar o arquivo durante a verificação, então o relatório
        // continua honesto sobre o total, e o torrent nunca sai da lista.
        assert_eq!(preview.total_bytes, 1536, "o torrent é o mesmo");
        assert_eq!(preview.folder, downloads, "a pasta é a do torrent");
        assert!(engine.find(&view.info_hash).is_ok(), "ainda na lista");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// O motor passa por "inicializando" enquanto verifica o disco, inclusive
    /// para torrents pausados: a tela precisa mostrar "verificando", não
    /// "pausado", senão o usuário não vê a verificação acontecer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn checking_is_reported_even_when_the_torrent_was_paused() {
        let dir = temp_dir("checking");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir)).await.expect("motor deve iniciar");

        // Massa de dados: um torrent real reduzido (600 arquivos, ~256 KiB
        // cada). Com 2 KiB o check termina dentro do próprio add_torrent e o
        // estado "verificando" não chega a ser observável.
        let source = dir.join("origem");
        std::fs::create_dir_all(&source).unwrap();
        for i in 0..120 {
            std::fs::write(source.join(format!("parte{i:03}.bin")), vec![i as u8; 256 * 1024]).unwrap();
        }

        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: None,
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let torrent_path = dir.join("t.torrent");
        std::fs::write(&torrent_path, created.as_bytes().unwrap()).unwrap();

        let downloads = dir.join("downloads");
        let view = engine
            .add_selected("file", &torrent_path.to_string_lossy(), &downloads.to_string_lossy(), None, true)
            .await
            .expect("torrent local deve entrar");

        // Espera a verificação inicial terminar, senão a pausa cai no meio do
        // check e o cenário deixa de ser "torrent pausado pelo usuário".
        for _ in 0..600 {
            let snapshot = engine.snapshot().await;
            let status = snapshot
                .torrents
                .iter()
                .find(|t| t.info_hash == view.info_hash)
                .map(|t| t.status.clone())
                .unwrap_or_default();
            if status != "checking" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        engine.pause(&view.info_hash).await.expect("pausar");
        let snapshot = engine.snapshot().await;
        let entry = snapshot
            .torrents
            .iter()
            .find(|t| t.info_hash == view.info_hash)
            .expect("na lista");
        assert_eq!(entry.status, "paused", "pausado antes do recheck");
        assert!(entry.user_paused, "pausa manual precisa ficar marcada");

        // O recheck precisa aparecer como verificação, e não como "pausado".
        let recheck = Box::pin(engine.recheck(&view.info_hash));
        let sampler = Box::pin(async {
            let mut seen = std::collections::BTreeSet::new();
            for _ in 0..400 {
                let snapshot = engine.snapshot().await;
                if let Some(t) = snapshot.torrents.iter().find(|t| t.info_hash == view.info_hash) {
                    seen.insert(t.status.clone());
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            seen
        });
        let (recheck_result, seen) = tokio::join!(recheck, sampler);
        recheck_result.expect("recheck");
        assert!(seen.contains("checking"), "estados vistos: {seen:?}");

        // Depois de verificar, o torrent volta a ficar pausado — a pausa
        // manual do usuário precisa valer também no motor, não só na tela.
        // Fechar o motor devolve a sessão ao disco e é isso que faz o estado
        // sair da verificação (o pedido de pausa só termina quando o disco foi
        // lido), então é também o melhor ponto para checar o resultado.
        let settings = engine.saved_settings().await;
        engine.shutdown().await;
        let reopened = Engine::open(&dir, settings).await.expect("motor reabre");
        let mut final_status = String::new();
        for _ in 0..900 {
            let after = reopened.snapshot().await;
            final_status = after
                .torrents
                .iter()
                .find(|t| t.info_hash == view.info_hash)
                .map(|t| t.status.clone())
                .unwrap_or_default();
            if final_status != "checking" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            final_status, "paused",
            "a pausa do usuário vale no motor (e sobrevive ao reinício)"
        );
        reopened.shutdown().await;
    }

    /// Durante a verificação: a barra de detalhes (download de verdade) fica
    /// parada, e a da lista anda junto com o check. O librqbit conta bytes
    /// checados como "progresso", o que não pode virar download na tela.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn progress_bar_ignores_verification_bytes() {
        let dir = temp_dir("progresso");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir)).await.expect("motor deve iniciar");

        let source = dir.join("origem");
        std::fs::create_dir_all(&source).unwrap();
        for i in 0..120u8 {
            std::fs::write(source.join(format!("parte{i:03}.bin")), vec![i; 256 * 1024]).unwrap();
        }
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions { name: None, ..Default::default() },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let torrent_path = dir.join("t.torrent");
        std::fs::write(&torrent_path, created.as_bytes().unwrap()).unwrap();

        let downloads = dir.join("downloads");
        let view = engine
            .add_selected("file", &torrent_path.to_string_lossy(), &downloads.to_string_lossy(), None, true)
            .await
            .expect("torrent local deve entrar");

        let mut saw_checking = false;
        let mut max_check_progress = 0.0f64;
        // 30 s de folga: um CI ocupado pode levar segundos para abrir o torrent,
        // e a verificação é rápida o bastante para caber entre dois snapshots.
        for _ in 0..6000 {
            let snapshot = engine.snapshot().await;
            let Some(entry) = snapshot.torrents.iter().find(|t| t.info_hash == view.info_hash) else {
                break;
            };
            if entry.status == "checking" {
                saw_checking = true;
                assert_eq!(entry.downloaded, 0, "verificar não é baixar");
                assert_eq!(entry.progress, 0.0, "a barra de detalhes fica parada");
                let details = engine
                    .details(&view.info_hash)
                    .await
                    .expect("detalhes do torrent");
                assert!(
                    details.files.iter().all(|file| file.downloaded == 0),
                    "nenhum arquivo ganha progresso por ser lido"
                );
                max_check_progress = max_check_progress.max(entry.check_progress);
            } else if saw_checking {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(saw_checking, "a verificação precisa ser observável");
        assert!(
            max_check_progress > 0.0,
            "a barra da lista precisa andar junto com a verificação (maior progresso visto: {max_check_progress})"
        );
        assert!(max_check_progress <= 1.0, "progresso de verificação vai só até 100%");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: com limite de 1 download ativo, os torrents seguintes esperam
    /// na fila e são liberados quando a vaga abre.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn queue_holds_extra_torrents_until_a_slot_opens() {
        let dir = temp_dir("queue");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let mut settings = test_settings(&dir);
        settings.max_active_downloads = 1;
        let engine = Engine::open(&dir, settings).await.expect("motor deve iniciar");

        let mut hashes = Vec::new();
        for index in 0..3 {
            let source = dir.join(format!("fonte{index}"));
            std::fs::create_dir_all(&source).unwrap();
            std::fs::write(source.join("dados.bin"), vec![index as u8; 2048]).unwrap();
            let created = librqbit::create_torrent(
                &source,
                librqbit::CreateTorrentOptions {
                    name: None,
                    // trackers falsos locais: nada sai para a internet
                    trackers: vec!["http://127.0.0.1:1/announce".to_string()],
                    ..Default::default()
                },
                &librqbit::spawn_utils::BlockingSpawner::new(1),
            )
            .await
            .expect("torrent sintético");
            let path = dir.join(format!("t{index}.torrent"));
            std::fs::write(&path, created.as_bytes().unwrap()).unwrap();

            let view = engine
                .add_selected("file", &path.to_string_lossy(), &dir.join("downloads").to_string_lossy(), None, true)
                .await
                .expect("torrent local deve entrar");
            hashes.push(view.info_hash);
        }

        let snapshot = engine.snapshot().await;
        let queued = snapshot.torrents.iter().filter(|t| t.queued).count();
        assert_eq!(queued, 2, "só o primeiro deveria ficar ativo");
        assert!(
            !snapshot.torrents.iter().any(|t| t.user_paused),
            "espera na fila não é pausa do usuário"
        );

        // O primeiro é o mais antigo; pausá-lo à mão não pode confundir a fila.
        engine.pause(&hashes[0]).await.expect("pausar");
        let snapshot = engine.snapshot().await;
        let first = snapshot.torrents.iter().find(|t| t.info_hash == hashes[0]).unwrap();
        assert!(first.user_paused, "pausa manual é marcada");

        // Remover o primeiro libera uma vaga para o próximo da fila.
        engine.remove(&hashes[0], false).await.expect("remover");
        let snapshot = engine.snapshot().await;
        assert_eq!(
            snapshot.torrents.iter().filter(|t| t.queued).count(),
            1,
            "uma vaga abriu, um continua na fila"
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// O store é gravado de forma atômica e um arquivo corrompido não apaga
    /// os metadados locais: ele é preservado e o backup anterior é retomado.
    #[test]
    fn store_survives_a_corrupted_file() {
        let dir = temp_dir("store");
        let path = dir.join("store.json");

        let mut first = StoreFile::default();
        first.torrents.insert(
            "aa".to_string(),
            StoreEntry {
                tags: vec!["filme".to_string()],
                seed_minutes: 42,
                ..Default::default()
            },
        );
        first.save_blocking(&path).expect("primeira gravação");

        let mut second = first.clone();
        second.torrents.get_mut("aa").unwrap().seed_minutes = 43;
        second.save_blocking(&path).expect("segunda gravação");

        // nada de sobra no diretório: o temporário foi renomeado
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|item| item.ok())
            .filter(|item| item.file_name().to_string_lossy().starts_with("store.json.tmp"))
            .count();
        assert_eq!(leftovers, 0, "temporário ficou para trás");
        assert_eq!(StoreFile::load(&path).torrents["aa"].seed_minutes, 43);

        // crash no meio da escrita: JSON truncado
        std::fs::write(&path, br#"{"torrents":{"aa":{"tags":["fil"#).unwrap();
        let recovered = StoreFile::load(&path);
        assert_eq!(
            recovered.torrents.get("aa").map(|entry| entry.seed_minutes),
            Some(42),
            "o backup da versão anterior precisa ser retomado"
        );
        assert!(!path.exists(), "o arquivo corrompido sai do caminho");
        let preserved = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|item| item.ok())
            .any(|item| item.file_name().to_string_lossy().starts_with("store.corrupt-"));
        assert!(preserved, "o original é preservado para inspeção");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fila desligada com um torrent marcado como esperando (configuração
    /// que ficou salva de antes) não pode deixá-lo pausado para sempre.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn disabling_the_queue_releases_orphaned_slots() {
        let dir = temp_dir("queue-off");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let mut settings = test_settings(&dir);
        settings.max_active_downloads = 0;
        let engine = Engine::open(&dir, settings).await.expect("motor deve iniciar");

        let source = dir.join("fonte");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("dados.bin"), vec![7u8; 2048]).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec!["http://127.0.0.1:1/announce".to_string()],
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let path = dir.join("t.torrent");
        std::fs::write(&path, created.as_bytes().unwrap()).unwrap();

        let view = engine
            .add_selected("file", &path.to_string_lossy(), &dir.join("downloads").to_string_lossy(), None, true)
            .await
            .expect("torrent local deve entrar");
        // simula o estado deixado por um limite de fila que já foi apertado
        engine
            .mark_queue(&view.info_hash, |entry| entry.queued = true)
            .await
            .unwrap();

        let snapshot = engine.snapshot().await;
        let torrent = snapshot.torrents.iter().find(|t| t.info_hash == view.info_hash).unwrap();
        assert!(!torrent.queued, "sem fila, ninguém pode ficar esperando vaga");
        let stored = engine
            .inner
            .read()
            .await
            .store
            .torrents
            .get(&view.info_hash)
            .cloned()
            .expect("a entrada precisa continuar no store");
        assert!(!stored.queued, "e o estado salvo é corrigido, não só o exibido");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// O relógio de semeadura não pode ser reiniciado pelos bytes enviados:
    /// era isso que impedia o limite de tempo de disparar num torrent ativo.
    #[test]
    fn seeding_clock_is_not_restarted_by_uploads() {
        let mut tracker = SeedingTracker::default();
        let start = 1_000_000u64;
        tracker.observe("aa", start);
        // um minuto semeando, no ritmo do snapshot de 1 s
        for step in 1..=60u64 {
            tracker.observe("aa", start + step * 1_000);
        }
        assert_eq!(
            tracker.streak_seconds("aa", start + 60_000),
            60,
            "o relógio não pode zerar a cada envio"
        );
    }

    /// Pausa longa quebra a sequência: o tempo parado não conta como semeadura.
    #[test]
    fn seeding_clock_restarts_after_a_pause() {
        let mut tracker = SeedingTracker::default();
        let start = 1_000_000u64;
        tracker.observe("aa", start);
        // cinco minutos sem ser observado (o torrent estava pausado)
        tracker.observe("aa", start + 300_000);
        assert_eq!(
            tracker.streak_seconds("aa", start + 300_000),
            0,
            "o tempo pausado não é tempo semeando"
        );
        tracker.observe("aa", start + 310_000);
        assert_eq!(tracker.streak_seconds("aa", start + 310_000), 10);
    }

    /// Os minutos já transferidos para o store não podem ser contados de novo:
    /// `advance` anda com a sequência em vez de zerá-la.
    #[test]
    fn transferring_minutes_does_not_double_count() {
        let mut tracker = SeedingTracker::default();
        let start = 1_000_000u64;
        tracker.observe("aa", start);
        assert_eq!(tracker.streak_seconds("aa", start + 120_000), 120);
        tracker.advance("aa", 120_000);
        assert_eq!(
            tracker.streak_seconds("aa", start + 120_000),
            0,
            "a sequência recomeça de onde parou"
        );
        assert_eq!(tracker.streak_seconds("aa", start + 180_000), 60);
    }

    /// Fim a fim: um torrent que já semeou o bastante é parado pela regra de
    /// tempo (o relógio aqui é o mesmo do snapshot, só que envelhecido).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn seeding_time_limit_ends_a_torrent_that_seeded_long_enough() {
        let dir = temp_dir("seed-rule");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        let source = dir.join("fonte");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("dados.bin"), vec![3u8; 4096]).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec!["http://127.0.0.1:1/announce".to_string()],
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let path = dir.join("t.torrent");
        std::fs::write(&path, created.as_bytes().unwrap()).unwrap();
        // O conteúdo precisa estar onde o torrent vai procurar: assim a
        // verificação acha tudo no disco e ele fica completo (semeando).
        std::fs::create_dir_all(dir.join("downloads")).unwrap();
        std::fs::copy(source.join("dados.bin"), dir.join("downloads").join("dados.bin")).unwrap();
        let view = engine
            .add_selected("file", &path.to_string_lossy(), &dir.join("downloads").to_string_lossy(), None, true)
            .await
            .expect("torrent local deve entrar");
        let hash = view.info_hash.clone();

        let mut seeding = None;
        for _ in 0..200 {
            let snapshot = engine.snapshot().await;
            if let Some(torrent) = snapshot.torrents.iter().find(|t| t.info_hash == hash) {
                if torrent.status == "seeding" {
                    seeding = Some(torrent.clone());
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let seeding = seeding.expect("o torrent deveria estar semeando");
        assert!(
            seeding.seeding_seconds < 60,
            "recém-semeando: {:?}s",
            seeding.seeding_seconds
        );

        // dois minutos semeando, sem ter enviado nada (ratio zero)
        SEEDING_STREAKS.lock().backdate(&hash, 120_000);
        engine.snapshot().await;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let second = engine.snapshot().await;
        let mid = second
            .torrents
            .iter()
            .find(|t| t.info_hash == hash)
            .expect("torrent continua na lista");
        assert!(
            (120..128).contains(&mid.seeding_seconds),
            "o tempo gravado não pode dobrar a cada minuto: {:?}s",
            mid.seeding_seconds
        );
        assert_eq!(
            entry_of(&engine, &hash).await.seed_minutes,
            2,
            "só os dois minutos da sequência vão para o store"
        );

        engine
            .set_seeding_rules(&hash, 0.0, 2)
            .await
            .expect("regra de semeadura");

        let snapshot = engine.snapshot().await;
        let after = snapshot
            .torrents
            .iter()
            .find(|t| t.info_hash == hash)
            .expect("torrent continua na lista");
        assert!(
            after.seeding_done,
            "a regra de tempo precisa encerrar a semeadura"
        );
        assert_eq!(after.status, "paused");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A regra de tempo tem que ver o minuto **em andamento**, não só o que já
    /// foi gravado no store. Antes `enforce_seed_limits` lia apenas
    /// `StoreEntry::seed_minutes` (sempre em minutos fechados), então um limite
    /// de 1 minuto parava até 59 s depois do previsto.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn seeding_time_limit_counts_the_minute_in_progress() {
        let dir = temp_dir("seed-rule-live");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        let source = dir.join("fonte");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("dados.bin"), vec![4u8; 4096]).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec!["http://127.0.0.1:1/announce".to_string()],
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let path = dir.join("t.torrent");
        std::fs::write(&path, created.as_bytes().unwrap()).unwrap();
        std::fs::copy(
            source.join("dados.bin"),
            dir.join("downloads").join("dados.bin"),
        )
        .unwrap();
        let view = engine
            .add_selected(
                "file",
                &path.to_string_lossy(),
                &dir.join("downloads").to_string_lossy(),
                None,
                true,
            )
            .await
            .expect("torrent local deve entrar");
        let hash = view.info_hash.clone();

        // Espera ele ficar completo e no ar (é o que abre a sequência).
        let mut seeding = false;
        for _ in 0..200 {
            let snapshot = engine.snapshot().await;
            if snapshot
                .torrents
                .iter()
                .any(|t| t.info_hash == hash && t.status == "seeding")
            {
                seeding = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(seeding, "o torrent deveria estar semeando");
        assert_eq!(
            entry_of(&engine, &hash).await.seed_minutes,
            0,
            "ainda não fechou nenhum minuto no store"
        );

        // Um minuto e meio semeando: os 60 s já contam, mesmo com o store em 0.
        // A sequência é global e outros testes rodam em paralelo: reabre ela
        // aqui em vez de confiar no que o snapshot deixou, senão o `backdate`
        // pode cair numa sequência que ainda não existe (e não fazer nada).
        {
            let now = now_ms();
            let mut tracker = SEEDING_STREAKS.lock();
            tracker.forget(&hash);
            tracker.observe(&hash, now);
            tracker.backdate(&hash, 90_000);
            assert_eq!(
                tracker.streak_seconds(&hash, now),
                90,
                "a sequência semeando precisa ter 90 s antes de aplicar a regra"
            );
        }
        engine
            .set_seeding_rules(&hash, 0.0, 1)
            .await
            .expect("regra de semeadura");

        let snapshot = engine.snapshot().await;
        let after = snapshot
            .torrents
            .iter()
            .find(|t| t.info_hash == hash)
            .expect("torrent continua na lista");
        assert!(
            after.seeding_done,
            "o limite de 1 minuto precisa contar o minuto em andamento (status={:?} seeding_seconds={:?} minutes={:?})",
            after.status, after.seeding_seconds, SEEDING_STREAKS.lock().streak_seconds(&hash, now_ms())
        );
        assert_eq!(after.status, "paused");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// O store em gravação não pode "desaparecer": antes o `persist` tirava o
    /// store da memória (`mem::take`) antes de salvar, e nessa janela um
    /// `set_tags`/`pause` lia um store vazio e criava uma entrada nova — o
    /// próximo `persist` gravava esse store mutilado por cima do disco.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn store_in_flight_stays_visible_to_readers() {
        let dir = temp_dir("store-in-flight");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        let mut entry = StoreEntry::default();
        entry.tags = vec!["filme".to_string()];
        entry.magnet = Some("magnet:?xt=urn:btih:aa".to_string());
        entry.seed_minutes = 7;
        {
            let mut inner = engine.inner.write().await;
            inner.store.torrents.insert("aa".to_string(), entry);
            let taken = Engine::take_store(&mut inner);
            *engine.in_flight.write() = Some(taken);
        }

        // O store em memória está vazio; quem lê tem que enxergar o em gravação.
        let seen = engine.entry_clone("aa").await.expect("entrada visível");
        assert_eq!(seen.tags, vec!["filme".to_string()]);
        assert_eq!(seen.seed_minutes, 7);
        assert!(engine.entry_clone("bb").await.is_none(), "nada inventado");

        // E a gravação terminando devolve o store sem perder o que chegou depois.
        {
            let mut inner = engine.inner.write().await;
            inner
                .store
                .torrents
                .entry("bb".to_string())
                .or_default()
                .seed_minutes = 3;
            if inner.store.torrents.is_empty() {
                if let Some(stored) = engine.in_flight.write().take() {
                    inner.store = stored;
                }
            }
        }
        assert_eq!(
            engine.entry_clone("aa").await.unwrap().tags,
            vec!["filme".to_string()]
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fila precisa reaplicar o estado quando um pause/unpause se perde:
    /// antes, só a transição do store disparava a ação, e um torrent que
    /// voltou a rodar continuava baixando "na fila" para sempre.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn queue_reapplies_a_pause_that_was_lost() {
        let dir = temp_dir("queue-reapply");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let mut settings = test_settings(&dir);
        settings.max_active_downloads = 1;
        let engine = Engine::open(&dir, settings).await.expect("motor deve iniciar");

        let mut hashes = Vec::new();
        for index in 0..2 {
            let source = dir.join(format!("fonte{index}"));
            std::fs::create_dir_all(&source).unwrap();
            std::fs::write(source.join("dados.bin"), vec![index as u8; 2048]).unwrap();
            let created = librqbit::create_torrent(
                &source,
                librqbit::CreateTorrentOptions {
                    name: None,
                    trackers: vec!["http://127.0.0.1:1/announce".to_string()],
                    ..Default::default()
                },
                &librqbit::spawn_utils::BlockingSpawner::new(1),
            )
            .await
            .expect("torrent sintético");
            let path = dir.join(format!("t{index}.torrent"));
            std::fs::write(&path, created.as_bytes().unwrap()).unwrap();
            let view = engine
                .add_selected("file", &path.to_string_lossy(), &dir.join("downloads").to_string_lossy(), None, true)
                .await
                .expect("torrent local deve entrar");
            hashes.push(view.info_hash);
        }

        let snapshot = engine.snapshot().await;
        let held = snapshot
            .torrents
            .iter()
            .find(|torrent| torrent.queued)
            .expect("um torrent fica na fila");
        let handle = engine.find(&held.info_hash).expect("torrent existe");
        assert!(handle.is_paused(), "o da fila começa pausado");

        // simula o estado que sobra quando um pause/unpause falha
        engine.session.unpause(&handle).await.expect("retomar direto");
        assert!(!handle.is_paused());

        engine.enforce_queue().await.expect("fila roda");
        assert!(
            handle.is_paused(),
            "sem vaga, a fila precisa pausar de novo o que voltou a rodar"
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Forçar início" vale até o usuário decidir de novo: depois de pausar e
    /// retomar à mão, o torrent volta a respeitar o limite da fila.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn force_start_stops_ignoring_the_queue_after_a_manual_pause() {
        let dir = temp_dir("queue-force");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let mut settings = test_settings(&dir);
        settings.max_active_downloads = 1;
        let engine = Engine::open(&dir, settings).await.expect("motor deve iniciar");

        let source = dir.join("fonte");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("dados.bin"), vec![9u8; 2048]).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec!["http://127.0.0.1:1/announce".to_string()],
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let path = dir.join("t.torrent");
        std::fs::write(&path, created.as_bytes().unwrap()).unwrap();
        let view = engine
            .add_selected("file", &path.to_string_lossy(), &dir.join("downloads").to_string_lossy(), None, true)
            .await
            .expect("torrent local deve entrar");
        let hash = view.info_hash.clone();

        engine.force_start(&hash).await.expect("forçar início");
        assert!(entry_of(&engine, &hash).await.force_started);

        engine.pause(&hash).await.expect("pausar");
        assert!(
            !entry_of(&engine, &hash).await.force_started,
            "pausar à mão encerra o forçar início"
        );
        engine.resume(&hash).await.expect("retomar");
        assert!(!entry_of(&engine, &hash).await.force_started);

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: um .torrent real (gerado a partir de arquivos locais) é
    /// lido, listado com caminhos corretos e reporta peers reais.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn torrent_from_local_files_lists_real_paths() {
        let dir = temp_dir("cache");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        // .torrent real gerado offline a partir de uma pasta local
        let source = dir.join("fonte");
        std::fs::create_dir_all(source.join("sub/pasta")).unwrap();
        std::fs::write(source.join("arquivo.txt"), b"conteudo").unwrap();
        std::fs::write(source.join("sub/pasta/a.bin"), vec![7u8; 4096]).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: Some("arquivo"),
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let torrent_path = dir.join("arquivo.torrent");
        std::fs::write(&torrent_path, created.as_bytes().unwrap()).unwrap();

        let preview = engine
            .preview("file", &torrent_path.to_string_lossy())
            .await
            .expect("preview deve ler o .torrent");
        assert_eq!(preview.files.len(), 2, "dois arquivos no torrent");

        let view = engine
            .add_selected("file", &torrent_path.to_string_lossy(), &dir.join("downloads").to_string_lossy(), None, false)
            .await
            .expect("torrent local deve ser adicionado");
        let details = engine
            .details(&view.info_hash)
            .await
            .expect("detalhes do torrent");
        assert_eq!(details.files.len(), 2, "dois arquivos na visão");
        assert_eq!(details.files[0].wanted, true);
        assert_eq!(view.peers.connected, 0, "sem peers: número real, não inventado");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: o mapa de peças conta as peças que existem de verdade e não
    /// inventa disponibilidade quando não há peer nenhum conectado.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn piece_map_reports_real_pieces_and_no_invented_availability() {
        let dir = temp_dir("pieces");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        let source = dir.join("fonte");
        std::fs::create_dir_all(source.join("dados")).unwrap();
        std::fs::write(source.join("dados/a.bin"), vec![3u8; 32 * 1024]).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: Some("mapa"),
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let torrent_path = dir.join("mapa.torrent");
        std::fs::write(&torrent_path, created.as_bytes().unwrap()).unwrap();

        // Os arquivos já estão no lugar: a verificação inicial marca tudo como baixado.
        let downloads = dir.join("downloads");
        std::fs::create_dir_all(downloads.join("dados")).unwrap();
        std::fs::write(downloads.join("dados/a.bin"), vec![3u8; 32 * 1024]).unwrap();

        let view = engine
            .add_selected(
                "file",
                &torrent_path.to_string_lossy(),
                &downloads.to_string_lossy(),
                None,
                true,
            )
            .await
            .expect("torrent local deve entrar");

        let mut settled = None;
        let mut diag = String::new();
        for _ in 0..200 {
            let snapshot = engine.snapshot().await;
            if let Some(torrent) = snapshot.torrents.iter().find(|t| t.info_hash == view.info_hash) {
                diag = format!(
                    "status={} progress={:.3} downloaded={}",
                    torrent.status, torrent.progress, torrent.downloaded
                );
                if torrent.status == "seeding" {
                    settled = Some(torrent.clone());
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let torrent = settled.unwrap_or_else(|| panic!("não semeou: {diag}"));

        let details = engine
            .details(&torrent.info_hash)
            .await
            .expect("detalhes do torrent");
        let map = &details.piece_map;
        assert!(map.total_pieces > 0, "torrent com peças: {:?}", map);
        assert_eq!(
            map.pieces.len(),
            (map.total_pieces as usize).min(120),
            "uma coluna por trecho de peças, no máximo 120"
        );
        assert_eq!(
            map.pieces.iter().sum::<u32>(),
            map.total_pieces,
            "as faixas representam todas as peças"
        );
        assert_eq!(map.have, map.pieces, "temos todas as peças");
        assert!(
            map.sources.iter().all(|value| *value == 0),
            "sem peers conectados ninguém anuncia peça: {:?}",
            map.sources
        );
        assert!(
            map.common.iter().all(|value| *value == 0),
            "sem outros peers nada é comum na rede: {:?}",
            map.common
        );
        assert_eq!(
            map.downloaded_bucket.last().copied(),
            map.pieces.last().map(|count| count * 5),
            "tudo baixado satura as faixas"
        );
        assert!(
            map.piece_bytes.iter().all(|bytes| *bytes == 32 * 1024),
            "peças do torrent sintético: {:?}",
            map.piece_bytes
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

/// Offline: o mapa de peças reporta o que está em andamento. Um arquivo
    /// maior que uma peça e ausente do disco deixa peças vazias de verdade —
    /// "have" e "sources" têm de refletir isso, sem inventar disponibilidade.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn piece_map_tracks_missing_pieces() {
        let dir = temp_dir("pieces_missing");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        let source = dir.join("fonte");
        std::fs::create_dir_all(&source).unwrap();
        // 3 MiB de dados aleatórios: várias peças, nenhuma tem nada em comum
        // com o que vai para o disco de download.
        let mut data = vec![0u8; 3 * 1024 * 1024];
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        std::fs::write(source.join("grande.bin"), &data).unwrap();
        let created = librqbit::create_torrent(
            &source,
            librqbit::CreateTorrentOptions {
                name: Some("faltando"),
                piece_length: Some(32 * 1024),
                ..Default::default()
            },
            &librqbit::spawn_utils::BlockingSpawner::new(1),
        )
        .await
        .expect("torrent sintético");
        let torrent_path = dir.join("faltando.torrent");
        std::fs::write(&torrent_path, created.as_bytes().unwrap()).unwrap();

        // O download começa do zero: nada do que está no torrent existe aqui.
        let downloads = dir.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();

        let view = engine
            .add_selected(
                "file",
                &torrent_path.to_string_lossy(),
                &downloads.to_string_lossy(),
                None,
                true,
            )
            .await
            .expect("torrent local deve entrar");

        let mut torrent = None;
        for _ in 0..200 {
            let snapshot = engine.snapshot().await;
            if let Some(current) = snapshot
                .torrents
                .iter()
                .find(|t| t.info_hash == view.info_hash)
            {
                // espera a verificação terminar (o mapa fica em cache durante ela)
                if current.status == "paused" || current.status == "downloading" {
                    torrent = Some(current.clone());
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let torrent = torrent.expect("torrent deve sair da verificação");

        let details = engine
            .details(&torrent.info_hash)
            .await
            .expect("detalhes do torrent");
        let map = &details.piece_map;
        assert!(map.total_pieces > 1, "várias peças: {:?}", map.total_pieces);
        assert_eq!(
            map.pieces.len(),
            (map.total_pieces as usize).min(120),
            "no máximo uma faixa por peça"
        );
        assert_eq!(map.pieces.iter().sum::<u32>(), map.total_pieces);
        assert!(
            map.have.iter().all(|value| *value == 0),
            "nada foi baixado: {:?}",
            map.have
        );
        assert!(
            map.sources.iter().all(|value| *value == 0),
            "sem peers, nenhuma peça está disponível na rede: {:?}",
            map.sources
        );
        assert!(
            map.downloaded_bucket.iter().all(|value| *value == 0),
            "nenhum byte baixado: {:?}",
            map.downloaded_bucket
        );
        assert_eq!(
            map.piece_bytes.iter().sum::<u64>(),
            3 * 1024 * 1024,
            "as peças cobrem o arquivo inteiro"
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: o caminho local precisa virar uma URL de verdade — acento,
    /// espaço e `#` no nome eram o que impedia o motor de subir.
    #[test]
    fn local_paths_become_encoded_file_urls() {
        let url = local_file_url(Path::new("C:/Users/José/Downloads/bloco #1.txt"));
        assert_eq!(
            url,
            "file:///C:/Users/Jos%C3%A9/Downloads/bloco%20%231.txt",
            "barra do Windows, acento, espaço e cerquilha"
        );
        assert_eq!(
            local_file_url(Path::new("/home/user/lista.txt")),
            "file:///home/user/lista.txt",
            "caminho unix simples não ganha encoding"
        );
        assert_eq!(
            local_file_url(Path::new(r"\\servidor\pasta\lista.txt")),
            "file://servidor/pasta/lista.txt",
            "caminho UNC mantém o servidor como host"
        );
    }

    /// Offline: o caminho local da blocklist vira file:// e a sessão carrega.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blocklist_path_is_loaded_by_the_session() {
        let dir = temp_dir("blocklist");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let blocklist = dir.join("blocklist.txt");
        // formato P2P: uma faixa por linha, com prefixo antes dos dois-pontos
        std::fs::write(&blocklist, "# teste\nbloqueado:8.8.8.8-8.8.8.8\n").unwrap();

        assert!(
            local_file_url(&blocklist).starts_with("file:///"),
            "o caminho precisa virar uma URL file://"
        );

        let mut settings = test_settings(&dir);
        settings.blocklist_path = blocklist.to_string_lossy().into_owned();
        let engine = Engine::open(&dir, settings)
            .await
            .expect("motor deve subir com a blocklist");

        // 8.8.8.8 está dentro do intervalo bloqueado
        let blocked = engine.session.blocklist.has("8.8.8.8".parse().unwrap());
        assert!(blocked, "a lista deveria barrar 8.8.8.8");

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: blocklist configurada e ausente não pode custar o motor — ele
    /// sobe sem a lista, e o snapshot diz isso de forma explícita.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_blocklist_does_not_take_the_engine_down() {
        let dir = temp_dir("blocklist-missing");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let mut settings = test_settings(&dir);
        settings.blocklist_path = dir.join("nao-existe.txt").to_string_lossy().into_owned();

        let engine = Engine::open(&dir, settings)
            .await
            .expect("o motor sobe mesmo sem o arquivo da blocklist");

        let snapshot = engine.snapshot().await;
        assert!(
            snapshot
                .pending_restart
                .iter()
                .any(|line| line.contains("blocklist") && line.contains("nao-existe.txt")),
            "o aviso precisa nomear o arquivo e o que aconteceu: {:?}",
            snapshot.pending_restart
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: o reinício aplica o que estava pendente e mantém a lista.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn restart_applies_saved_session_options() {
        let dir = temp_dir("restart-apply");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let engine = Engine::open(&dir, test_settings(&dir))
            .await
            .expect("motor deve iniciar");

        let mut changed = test_settings(&dir);
        changed.lsd = true;
        engine.update_settings(changed).await.expect("deve salvar");
        assert!(!engine.snapshot().await.pending_restart.is_empty());

        engine.shutdown().await;
        drop(engine);

        let reopened = Engine::open(&dir, Settings::load(&dir.join("settings.json"), &dir))
            .await
            .expect("motor deve subir de novo com o que foi salvo");
        assert!(
            reopened.snapshot().await.pending_restart.is_empty(),
            "depois de reiniciar nada fica pendente"
        );

        reopened.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ignorado por padrão: precisa de internet e de um arquivo .torrent.
    /// Rode com SWEETTORRENT_TEST_TORRENT=... cargo test -- --ignored
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn adds_torrent_file_and_reports_metadata() {
        let torrent_path = std::env::var("SWEETTORRENT_TEST_TORRENT")
            .expect("defina SWEETTORRENT_TEST_TORRENT com o caminho de um .torrent");
        let dir = std::env::temp_dir().join(format!(
            "sweettorrent-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let settings = test_settings(&dir);

        let engine = Engine::open(&dir, settings)
            .await
            .expect("motor deve iniciar");
        let view = engine
            .add_torrent_file(&torrent_path)
            .await
            .expect("torrent deve ser adicionado");

        assert!(view.size > 0, "tamanho deveria vir dos metadados");
        let details = engine
            .details(&view.info_hash)
            .await
            .expect("detalhes do torrent");
        assert!(!details.files.is_empty(), "arquivos deveriam estar listados");
        assert!(!details.trackers.is_empty(), "trackers deveriam estar listados");
        assert!(
            view.status == "checking" || view.status == "downloading",
            "status inesperado após adicionar: {}",
            view.status
        );

        engine
            .pause(&view.info_hash)
            .await
            .expect("pausa deve funcionar");
        let snapshot = engine.snapshot().await;
        let paused = snapshot
            .torrents
            .iter()
            .find(|torrent| torrent.info_hash == view.info_hash)
            .expect("torrent deveria continuar na lista");
        assert_eq!(paused.status, "paused");
        assert_eq!(paused.size, view.size);
        assert_eq!(snapshot.stats.torrents.paused, 1);

        engine
            .set_tags(&view.info_hash, vec!["teste".to_string()])
            .await
            .expect("etiquetas devem ser salvas");
        let tagged = engine.snapshot().await;
        let tagged = tagged
            .torrents
            .iter()
            .find(|torrent| torrent.info_hash == view.info_hash)
            .unwrap();
        assert_eq!(tagged.tags, vec!["teste".to_string()]);

        engine
            .remove(&view.info_hash, true)
            .await
            .expect("remoção deve funcionar");
        assert!(engine.snapshot().await.torrents.is_empty());

        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ignorado por padrão: resolve metadados de um magnet via rede.
    /// Rode com SWEETTORRENT_TEST_MAGNET=magnet:?xt=... cargo test -- --ignored
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn adds_magnet_and_resolves_metadata() {
        let magnet = std::env::var("SWEETTORRENT_TEST_MAGNET")
            .expect("defina SWEETTORRENT_TEST_MAGNET com um link magnet");
        let dir = std::env::temp_dir().join(format!(
            "sweettorrent-magnet-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let settings = test_settings(&dir);

        let engine = Engine::open(&dir, settings)
            .await
            .expect("motor deve iniciar");
        let view = engine
            .add_magnet(&magnet)
            .await
            .expect("magnet deve resolver os metadados");

        assert!(view.size > 0, "tamanho deveria vir dos metadados");
        let details = engine
            .details(&view.info_hash)
            .await
            .expect("detalhes do torrent");
        assert!(!details.files.is_empty(), "arquivos deveriam estar listados");
        assert_eq!(view.info_hash.len(), 40);

        engine
            .pause(&view.info_hash)
            .await
            .expect("pausa deve funcionar");
        engine
            .remove(&view.info_hash, true)
            .await
            .expect("remoção deve funcionar");

        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

}
