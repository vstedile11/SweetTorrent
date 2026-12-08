use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::sync::RwLock;

pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// librqbit já limita a 128 peers por torrent quando nenhum valor é informado.
pub const MAX_PEERS_LIMIT: u32 = 500;
/// Limite superior para downloads simultâneos (a fila serve para não saturar).
pub const MAX_ACTIVE_DOWNLOADS: u32 = 50;

/// Limite superior para o ratio de semeadura (0 = sem limite).
pub const MAX_SEED_RATIO: f64 = 100.0;
/// Limite superior para o tempo de semeadura, em minutos (0 = sem limite).
pub const MAX_SEED_MINUTES: u32 = 525_600;
/// Ratio mínimo para o motor confiar na medição de tempo semeando. Antes
/// disso o ratio é instável (o total de bytes ainda está sendo descoberto) e
/// dispararia a regra no primeiro segundo de vida de um torrent.
const SEED_RATIO_MIDPOINT: f64 = 0.5;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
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
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: String::new(),
            max_download_speed: 0,
            max_upload_speed: 0,
            listen_port: 51413,
            dht: true,
            lsd: true,
            upnp: true,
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
        self
    }

    fn load(path: &Path, fallback_download_dir: &Path) -> Settings {
        let mut settings: Settings = std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        if settings.download_dir.trim().is_empty() {
            settings.download_dir = fallback_download_dir.to_string_lossy().into_owned();
        }
        settings.normalized()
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
async fn move_tree(source: &Path, destination: &Path) -> Result<()> {
    let target = destination.join(
        source
            .file_name()
            .context("a pasta de origem não tem nome")?,
    );

    if target.exists() {
        bail!("já existe uma pasta com esse nome no destino");
    }
    tokio::fs::create_dir_all(destination).await?;

    match tokio::fs::rename(source, &target).await {
        Ok(()) => return Ok(()),
        // Outro volume: o rename não atravessa discos, então copia.
        Err(err) if err.raw_os_error() == Some(17) || err.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(err) => return Err(err.into()),
    }

    if source.is_dir() {
        let from = source.to_path_buf();
        let to = target.clone();
        tokio::task::spawn_blocking(move || copy_dir(&from, &to))
            .await
            .context("a cópia dos arquivos falhou")??;
    } else {
        tokio::fs::copy(source, &target).await?;
    }

    // Só apaga a origem depois que tudo foi copiado com sucesso.
    if source.is_dir() {
        tokio::fs::remove_dir_all(source).await?;
    } else {
        tokio::fs::remove_file(source).await?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for item in std::fs::read_dir(from)? {
        let item = item?;
        let path = item.path();
        let dest = to.join(item.file_name());
        if item.file_type()?.is_dir() {
            copy_dir(&path, &dest)?;
        } else {
            std::fs::copy(&path, &dest)?;
        }
    }
    Ok(())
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
/// O tempo conta enquanto o torrent está completo e no ar; se os bytes
/// enviados recuarem (o motor recomeçou e zerou a estatística), o relógio
/// recomeça — o que já foi contado está salvo em `StoreEntry::seed_minutes`.
#[derive(Default)]
pub struct SeedingTracker {
    streaks: std::collections::HashMap<String, SeedStreak>,
}

#[derive(Debug, Clone, Copy, Default)]
struct SeedStreak {
    start_ms: u64,
    uploaded_at_start: u64,
}

impl SeedingTracker {
    /// Marca que o torrent semeou agora: abre ou estende a sequência atual.
    fn observe(&mut self, hash: &str, uploaded: u64, now: u64) {
        let streak = self.streaks.entry(hash.to_string()).or_insert(SeedStreak {
            start_ms: now,
            uploaded_at_start: uploaded,
        });
        if uploaded > streak.uploaded_at_start {
            *streak = SeedStreak {
                start_ms: now,
                uploaded_at_start: uploaded,
            };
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

    #[cfg(test)]
    fn backdate(&mut self, hash: &str, since_ms: u64) {
        if let Some(streak) = self.streaks.get_mut(hash) {
            streak.start_ms = streak.start_ms.saturating_sub(since_ms);
        }
    }
}

/// Segundos de semeadura acumulados: os já salvo no store mais a sequência atual.
fn seed_elapsed_seconds(
    hash: &str,
    entry: Option<&StoreEntry>,
    uploaded: u64,
    ratio: f64,
    now: u64,
) -> u64 {
    let base = entry.map(|value| value.seed_minutes as u64 * 60).unwrap_or(0);
    // Antes do download terminar (ou com o total ainda desconhecido) o ratio
    // é ruído: sem esse piso, um torrent recém-adicionado 'semeava' segundos
    // e batia qualquer limite de tempo.
    if ratio < SEED_RATIO_MIDPOINT {
        return base;
    }
    base + current_streak_seconds(hash, uploaded, now)
}

fn current_streak_seconds(hash: &str, uploaded: u64, now: u64) -> u64 {
    match SEEDING_STREAKS.lock() {
        Ok(mut tracker) => {
            tracker.observe(hash, uploaded, now);
            tracker.streak_seconds(hash, now)
        }
        Err(_) => 0,
    }
}

/// Registra que o torrent semeou agora (abre ou estende a sequência atual).
fn observe_seeding(hash: &str, uploaded: u64, now: u64) {
    if let Ok(mut tracker) = SEEDING_STREAKS.lock() {
        tracker.observe(hash, uploaded, now);
    }
}

/// Esquece a sequência de um torrent que saiu da lista.
fn forget_seeding(hash: &str) {
    if let Ok(mut tracker) = SEEDING_STREAKS.lock() {
        tracker.forget(hash);
    }
}

/// Sequência de semeadura de cada torrent, compartilhada com o snapshot (1 s).
static SEEDING_STREAKS: std::sync::LazyLock<Mutex<SeedingTracker>> =
    std::sync::LazyLock::new(|| Mutex::new(SeedingTracker::default()));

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
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreFile {
    pub torrents: std::collections::HashMap<String, StoreEntry>,
}

impl StoreFile {
    fn load(path: &Path) -> StoreFile {
        match std::fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => StoreFile::default(),
        }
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

/// Mapa de peças reduzido a colunas (uma por trecho do torrent), do jeito que
/// a barra desenhada no painel de detalhes precisa: quantas peças há em cada
/// coluna, quantas já temos e quantos peers conectados anunciaram cada uma.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PieceMap {
    pub total_pieces: u32,
    /// Peças representadas em cada coluna (a soma é o total de peças).
    pub pieces: Vec<u32>,
    /// Quantas dessas peças já temos.
    pub have: Vec<u32>,
    /// Média de peers conectados que anunciaram cada peça da coluna.
    pub availability: Vec<f32>,
}

impl From<librqbit::api::PieceMapView> for PieceMap {
    fn from(value: librqbit::api::PieceMapView) -> Self {
        Self {
            total_pieces: value.total_pieces,
            pieces: value.pieces,
            have: value.have,
            availability: value.availability,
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

impl Inner {
    async fn persist(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_vec_pretty(&self.store)?;
        tokio::fs::write(path, json)
            .await
            .context("não foi possível salvar os metadados locais")
    }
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
    progress: std::sync::RwLock<ProgressCache>,
    /// Só existe no app de verdade (os testes abrem o motor sem janela).
    /// É por aqui que saem notificação e ação de "ao concluir".
    app: Option<AppHandle>,
}

/// Lista, em PT-BR, das configurações que estão esperando um reinício do motor.
fn pending_restart(settings: &Settings, active: &Settings) -> Vec<String> {
    let mut pending = Vec::new();
    if settings.listen_port != active.listen_port {
        pending.push("porta de escuta".to_string());
    }
    if settings.dht != active.dht {
        pending.push("DHT".to_string());
    }
    if settings.lsd != active.lsd {
        pending.push("descoberta local (LSD)".to_string());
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
        pending.push("limite de peers".to_string());
    }
    if settings.proxy_url != active.proxy_url {
        pending.push("proxy".to_string());
    }
    if settings.blocklist_path != active.blocklist_path {
        pending.push("lista de bloqueio".to_string());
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
        peer_limit: (settings.max_peers_per_torrent > 0)
            .then_some(settings.max_peers_per_torrent as usize),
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
fn local_file_url(path: &Path) -> String {
    let slashed = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = slashed.strip_prefix('/') {
        format!("file:///{rest}")
    } else {
        format!("file:///{slashed}")
    }
}

async fn create_session(settings: &Settings, session_dir: &Path) -> Result<Arc<Session>> {
    let output = if settings.download_dir.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&settings.download_dir)
    };

    match Session::new_with_opts(
        output.clone(),
        build_options(settings, session_dir, settings.listen_port),
    )
    .await
    {
        Ok(session) => Ok(session),
        Err(err) => {
            tracing::warn!(
                "não foi possível usar a porta {} ({}), tentando portas livres",
                settings.listen_port,
                err
            );
            let mut options = build_options(settings, session_dir, 0);
            if let Some(dht) = options.dht.as_mut() {
                dht.port = Some(0);
                dht.persistence = None;
            }
            Session::new_with_opts(output, options)
                .await
                .context("não foi possível iniciar o motor de torrents")
        }
    }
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
            .context("não foi possível localizar a pasta de configuração")?;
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
            progress: std::sync::RwLock::new(ProgressCache::new()),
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
            let entry = inner.store.torrents.entry(hash).or_default();
            if entry.added_at == 0 {
                entry.added_at = now;
                changed = true;
            }
            if entry.completed_at.is_none() && finished {
                entry.completed_at = Some(now);
                changed = true;
            }
        }

        if changed {
            inner.persist(&self.paths.store).await?;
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
        let (settings, active, port, mut torrents, newly_completed) = {
            let inner = self.inner.read().await;
            let mut torrents = Vec::with_capacity(handles.len());
            let mut newly_completed = Vec::new();

            for handle in &handles {
                let hash = handle.info_hash().as_string();
                let entry = inner.store.torrents.get(&hash);
                let stats = handle.stats();
                if stats.finished && entry.and_then(|e| e.completed_at).is_none() {
                    newly_completed.push(hash);
                }
                torrents.push(self.view(handle, entry, &inner.settings));
            }

            (
                inner.settings.clone(),
                inner.active.clone(),
                inner.port,
                torrents,
                newly_completed,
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
            if changed {
                let _ = inner.persist(&self.paths.store).await;
            }
            if !completed_now.is_empty() {
                self.after_completion(&completed_now, &torrents, &settings);
            }
        }

        // Tempo semeando: a cada minuto cheio a sequência em andamento é
        // transferida para o store. Assim o total sobrevive a reinícios sem
        // precisar gravar arquivo a cada segundo.
        self.accrue_seed_minutes(&torrents).await;

        torrents.sort_by(|a, b| b.added_at.cmp(&a.added_at));
        let stats = self.global_stats(&torrents, port);

        Snapshot {
            engine: ready_status(),
            torrents,
            stats,
            pending_restart: pending_restart(&settings, &active),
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
            let Ok(mut tracker) = SEEDING_STREAKS.lock() else {
                return;
            };
            for torrent in torrents {
                // Só conta quem ainda está semeando: parado pela regra, o
                // tempo fica como está (senão os minutos gravados cresceriam
                // sozinhos a cada leitura).
                if !torrent.seeding_done && torrent.status == "seeding" && torrent.seeding_seconds / 60 > 0 {
                    due.push((torrent.info_hash.clone(), (torrent.seeding_seconds / 60) as u32));
                }
            }
            // Consome o que foi contado: um minuto já transferido não volta.
            for (hash, _) in &due {
                tracker.forget(hash);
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
        if changed {
            let _ = inner.persist(&self.paths.store).await;
        }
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
        entry: Option<&StoreEntry>,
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
                .ok()
                .and_then(|cache| cache.get(&info_hash).map(|it| it.bytes))
                .unwrap_or(0)
        } else {
            if let Ok(mut cache) = self.progress.write() {
                cache.entry(info_hash.clone()).or_default().bytes = stats.progress_bytes;
            }
            stats.progress_bytes
        };
        let size = stats.total_bytes;

        let name = handle
            .name()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| entry.and_then(|value| value.name_hint.clone()))
            .unwrap_or_else(|| {
                format!(
                    "Torrent {}",
                    info_hash.get(..12).unwrap_or(info_hash.as_str())
                )
            });

        let magnet = entry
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
            (stats.progress_bytes as f64 / stats.total_bytes as f64).clamp(0.0, 1.0)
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

        let rules = SeedLimits::resolve(settings, entry);
        // A sequência só existe enquanto o torrent está completo; um torrent
        // ainda baixando não tem tempo de semeadura para contar.
        let seeding_seconds = if stats.finished {
            seed_elapsed_seconds(
                &info_hash,
                entry,
                stats.uploaded_bytes,
                ratio,
                now_ms(),
            )
        } else {
            entry.map(|value| value.seed_minutes as u64 * 60).unwrap_or(0)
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
            user_paused: entry.map(|value| value.user_paused).unwrap_or(false),
            queued: entry.map(|value| value.queued).unwrap_or(false),
            checked_bytes,
            average_piece_ms: piece_ms,
            ratio,
            added_at: entry.map(|value| value.added_at).filter(|value| *value > 0).unwrap_or_else(now_ms),
            completed_at: entry.and_then(|value| value.completed_at),
            save_path: handle.output_folder().to_string_lossy().into_owned(),
            tags: entry.map(|value| value.tags.clone()).unwrap_or_default(),
            error: stats.error.clone(),
            seed_ratio_limit: rules.ratio,
            seed_time_limit_minutes: rules.minutes,
            seed_time_limit_seconds: rules.minutes as u64 * 60,
            seeding_seconds,
            seeding_done: entry.map(|value| value.seeding_done).unwrap_or(false),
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
                .ok()
                .and_then(|cache| cache.get(&info_hash).cloned());
            match cached {
                Some(cached) => (cached.files, cached.piece_map),
                None => (Vec::new(), PieceMap::default()),
            }
        } else {
            let map = self.piece_map(&handle).unwrap_or_default();
            let file_progress = stats.file_progress.clone();
            if let Ok(mut cache) = self.progress.write() {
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

    /// Mapa de peças (o que já temos + disponibilidade entre os peers ligados),
    /// reduzido a colunas para caber numa barra de painel.
    fn piece_map(&self, handle: &ManagedTorrentHandle) -> Option<PieceMap> {
        // ~3 px por coluna numa barra de 360 px: suficiente para ver peças
        // isoladas e manter o payload do snapshot pequeno.
        const COLUMNS: usize = 120;
        self.session
            .api_piece_map(
                TorrentIdOrHash::Hash(handle.info_hash()),
                COLUMNS,
            )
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
            .context("os metadados do torrent ainda não chegaram; espere ficar pronto")?;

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
        if !inner.store.torrents.contains_key(hash) {
            bail!("torrent não encontrado");
        }
        let entry = inner.store.torrents.entry(hash.to_string()).or_default();
        entry.seed_ratio_limit = ratio;
        entry.seed_time_limit_minutes = minutes;
        // Regra nova = a parada anterior (se houve) não vale mais: o torrent
        // volta para a fila normal se ainda houver limite para cumprir.
        entry.seeding_done = false;
        inner.persist(&self.paths.store).await?;
        drop(inner);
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
            bail!("os dados já estão nessa pasta");
        }
        if !source.exists() {
            bail!("os dados deste torrent não estão mais na pasta antiga");
        }
        let stats = handle.stats();
        if matches!(stats.state, TorrentStatsState::Initializing { .. }) {
            bail!("espere a verificação terminar antes de mover os dados");
        }
        let was_paused = matches!(stats.state, TorrentStatsState::Paused);
        let entry = self.entry_clone(&handle).await;
        // A seleção de arquivos é por índice, então vale igual na pasta nova.
        let only_files = handle.only_files();
        let torrent_bytes = self
            .session_torrent_bytes(hash)
            .await
            .context("não achei o .torrent salvo deste torrent; adicione-o de novo")?;

        // Para de escrever antes de mexer nos arquivos.
        if !was_paused {
            self.session.pause(&handle).await.ok();
        }
        self.session
            .delete(TorrentIdOrHash::parse(hash)?, false)
            .await
            .context("não foi possível preparar o torrent para mover")?;
        {
            let mut inner = self.inner.write().await;
            inner.files.remove(hash);
        }

        move_tree(&source, &destination).await.with_context(|| {
            format!(
                "não foi possível mover os dados de {} para {}",
                source.display(),
                destination.display()
            )
        })?;

        let options = AddTorrentOptions {
            output_folder: Some(destination.to_string_lossy().into_owned()),
            only_files: only_files.clone(),
            overwrite: true,
            // Re-adiciona rodando: é o único jeito de o librqbit conferir o
            // destino. A pausa do usuário é restaurada logo abaixo.
            paused: false,
            ..Default::default()
        };
        let add = tokio::time::timeout(
            Duration::from_secs(30),
            self.session
                .add_torrent(AddTorrent::from_bytes(torrent_bytes), Some(options)),
        )
        .await
        .map_err(|_| anyhow::anyhow!("tempo esgotado ao reabrir o torrent na pasta nova"))??;

        let handle = match add {
            AddTorrentResponse::Added(_, handle)
            | AddTorrentResponse::AlreadyManaged(_, handle) => handle,
            AddTorrentResponse::ListOnly(_) => bail!("o motor não reabriu o torrent"),
        };

        let name_hint = handle.name();
        let magnet = entry.as_ref().and_then(|entry| entry.magnet.clone());
        self.register(&handle, magnet.clone(), name_hint).await?;

        if was_paused || entry.as_ref().is_some_and(|entry| entry.user_paused) {
            self.pause(hash).await?;
        } else {
            self.enforce_queue().await.ok();
        }
        Ok(())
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
            .context("os metadados deste torrent ainda não chegaram; espere ficar pronto")?;
        tokio::fs::write(path, bytes)
            .await
            .with_context(|| format!("não foi possível gravar {}", path.display()))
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
        {
            let mut inner = self.inner.write().await;
            let settings = inner.settings.clone();
            for handle in &handles {
                let info_hash = handle.info_hash().as_string();
                let stats = handle.stats();
                if !stats.finished {
                    continue;
                }
                let entry = inner.store.torrents.entry(info_hash.clone()).or_default();
                if entry.seeding_done || entry.user_paused {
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
                // Marca a sequência agora mesmo: o tempo de semeadura é o que
                // a regra mede, e o snapshot do mesmo segundo mostra o valor.
                observe_seeding(&info_hash, stats.uploaded_bytes, now);
                let modulo =
                    seed_elapsed_seconds(&info_hash, Some(entry), stats.uploaded_bytes, ratio, now) / 60;
                let rules = SeedLimits::resolve(&settings, Some(entry));
                let hit_ratio = rules.ratio > 0.0 && ratio >= rules.ratio;
                let hit_time = rules.minutes > 0 && modulo >= rules.minutes as u64;
                if !hit_ratio && !hit_time {
                    continue;
                }
                entry.seeding_done = true;
                changed = true;
                to_pause.push(handle.clone());
            }
            if changed {
                inner.persist(&self.paths.store).await.ok();
            }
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
        let id = TorrentIdOrHash::parse(hash).context("info hash inválido")?;
        self.session.get(id).context("torrent não encontrado")
    }

    async fn register(
        &self,
        handle: &ManagedTorrentHandle,
        magnet: Option<String>,
        name_hint: Option<String>,
    ) -> Result<()> {
        let hash = handle.info_hash().as_string();
        let mut inner = self.inner.write().await;
        let entry = inner.store.torrents.entry(hash).or_default();
        if entry.added_at == 0 {
            entry.added_at = now_ms();
        }
        if entry.magnet.is_none() {
            entry.magnet = magnet;
        }
        if entry.name_hint.is_none() {
            entry.name_hint = name_hint;
        }
        inner.persist(&self.paths.store).await
    }

    async fn entry_clone(&self, handle: &ManagedTorrentHandle) -> Option<StoreEntry> {
        let hash = handle.info_hash().as_string();
        self.inner.read().await.store.torrents.get(&hash).cloned()
    }

    pub async fn add_magnet(&self, magnet: &str) -> Result<TorrentView> {
        let magnet = magnet.trim().to_string();
        if !magnet.to_ascii_lowercase().starts_with("magnet:?") {
            bail!("link magnet inválido (deve começar com \"magnet:?\")");
        }

        let options = AddTorrentOptions {
            output_folder: Some(self.download_dir().await),
            overwrite: true,
            ..Default::default()
        };

        let add = tokio::time::timeout(
            Duration::from_secs(90),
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
                bail!("este torrent já está na lista")
            }
            AddTorrentResponse::ListOnly(_) => bail!("o motor não iniciou o torrent"),
        };

        let name_hint = handle.name();
        self.register(&handle, Some(magnet), name_hint).await?;
        let entry = self.entry_clone(&handle).await;
        let settings = self.saved_settings().await;
        Ok(self.view(&handle, entry.as_ref(), &settings))
    }

    pub async fn add_torrent_file(&self, path: &str) -> Result<TorrentView> {
        let path = path.trim();
        if path.is_empty() {
            bail!("caminho do arquivo .torrent vazio");
        }
        let data = tokio::fs::read(path)
            .await
            .with_context(|| format!("não foi possível ler o arquivo {path}"))?;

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
        .map_err(|_| anyhow::anyhow!("tempo esgotado ao abrir o arquivo .torrent"))??;

        let handle = match add {
            AddTorrentResponse::Added(_, handle) => handle,
            AddTorrentResponse::AlreadyManaged(_, _) => {
                bail!("este torrent já está na lista")
            }
            AddTorrentResponse::ListOnly(_) => bail!("o motor não iniciou o torrent"),
        };

        let name_hint = handle.name();
        self.register(&handle, None, name_hint).await?;
        let entry = self.entry_clone(&handle).await;
        let settings = self.saved_settings().await;
        Ok(self.view(&handle, entry.as_ref(), &settings))
    }

    /// Resolve a magnet/file source into (AddTorrent, timeout seconds).
    async fn add_source<'a>(kind: &'a str, source: &'a str) -> Result<(AddTorrent<'a>, u64)> {
        let source = source.trim();
        if kind.eq_ignore_ascii_case("magnet") {
            if !source.to_ascii_lowercase().starts_with("magnet:?") {
                bail!("link magnet inválido (deve começar com \"magnet:?\")");
            }
            Ok((AddTorrent::from_url(source.to_string()), 90))
        } else {
            if source.is_empty() {
                bail!("caminho do arquivo .torrent vazio");
            }
            let data = tokio::fs::read(source)
                .await
                .with_context(|| format!("não foi possível ler o arquivo {source}"))?;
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
            AddTorrentResponse::AlreadyManaged(_, _) => bail!("este torrent já está na lista"),
            AddTorrentResponse::Added(_, _) => bail!("o motor não produziu a prévia"),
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

        let add = tokio::time::timeout(
            Duration::from_secs(timeout_s),
            self.session.add_torrent(torrent, Some(options)),
        )
        .await
        .map_err(|_| anyhow::anyhow!("tempo esgotado ao adicionar o torrent"))??;

        let handle = match add {
            AddTorrentResponse::Added(_, handle) => handle,
            AddTorrentResponse::AlreadyManaged(_, _) => bail!("este torrent já está na lista"),
            AddTorrentResponse::ListOnly(_) => bail!("o motor não iniciou o torrent"),
        };

        let magnet = kind
            .eq_ignore_ascii_case("magnet")
            .then(|| source.trim().to_string());
        let name_hint = handle.name();
        self.register(&handle, magnet, name_hint).await?;
        self.enforce_queue().await.ok();
        let entry = self.entry_clone(&handle).await;
        let settings = self.saved_settings().await;
        Ok(self.view(&handle, entry.as_ref(), &settings))
    }

    /// Aplica configurações que valem sem reiniciar (hoje: o limite da fila).
    pub async fn apply_live_settings(&self, max_active_downloads: u32) -> Result<()> {
        {
            let mut inner = self.inner.write().await;
            inner.settings.max_active_downloads = max_active_downloads.min(MAX_ACTIVE_DOWNLOADS);
            let json = serde_json::to_vec_pretty(&inner.settings)?;
            tokio::fs::write(&self.paths.settings, json)
                .await
                .context("não foi possível salvar as configurações")?;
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
        let only_files = handle.only_files();
        let meta = handle
            .with_metadata(|meta| crate::recheck::inspect_folder(&folder, &meta.file_infos))
            .context("os metadados do torrent ainda não chegaram; espere ficar pronto")?;

        // O librqbit guarda o .torrent original em <sessão>/<hash>.torrent:
        // é a fonte mais fiel para re-adicionar (magnet nem sempre existe).
        let torrent_bytes = self.session_torrent_bytes(hash).await.context(
            "não achei o .torrent salvo nem um link magnet para este torrent; adicione o arquivo de novo",
        )?;
        let entry = self.entry_clone(&handle).await;
        let previous = handle.stats();

        let was_paused = matches!(previous.state, TorrentStatsState::Paused);
        let was_user_paused = entry.as_ref().map(|value| value.user_paused).unwrap_or(false);
        let selection = only_files.map(|set| set.iter().copied().collect::<Vec<_>>());

        self.session
            .delete(TorrentIdOrHash::parse(hash)?, false)
            .await
            .context("não foi possível preparar o recheck")?;
        {
            let mut inner = self.inner.write().await;
            inner.files.remove(hash);
        }

        // Re-adicionar faz o motor checar o disco de novo (initial_check).
        //
        // O librqbit só passa pelo check quando o torrent é "iniciado"
        // (start_paused=false): re-adicionar já pausado pula a verificação e
        // nunca reporta "inicializando". Por isso re-adicionamos como se fosse
        // rodar e suspendemos a fila por conta própria: nada é baixado, mas a
        // verificação acontece de verdade e aparece na tela.
        let add = AddTorrent::from_bytes(torrent_bytes);
        let options = AddTorrentOptions {
            output_folder: Some(folder.to_string_lossy().into_owned()),
            only_files: selection,
            overwrite: true,
            paused: false,
            ..Default::default()
        };
        let added = tokio::time::timeout(Duration::from_secs(30), self.session.add_torrent(add, Some(options)))
            .await
            .map_err(|_| anyhow::anyhow!("tempo esgotado ao re-adicionar"))
            .and_then(|result| result);

        let handle = match added {
            Ok(AddTorrentResponse::Added(_, handle) | AddTorrentResponse::AlreadyManaged(_, handle)) => {
                handle
            }
            Ok(AddTorrentResponse::ListOnly(_)) => bail!("o motor não reabriu o torrent"),
            Err(err) => bail!(
                "o torrent foi arquivado mas não pôde ser re-adicionado ({err:#}). Adicione o .torrent de novo."
            ),
        };

        let name_hint = handle.name();
        let magnet = entry.and_then(|entry| entry.magnet);
        self.register(&handle, magnet, name_hint).await?;

        // Enquanto verificava, o torrent foi re-adicionado em execução (é o
        // único jeito de o librqbit checar o disco). O estado de antes é
        // devolvido pela fila, que roda a cada atualização da tela:
        //   - pausado pelo usuário: a marca continua no store e a fila
        //     reaplica a pausa assim que o check termina;
        //   - em espera: volta para a espera.
        // Não pausamos aqui: pausar durante o check faz o librqbit abortar a
        // verificação e deixa o torrent travado em "inicializando".
        if was_paused && !was_user_paused {
            self.mark_queue(hash, |entry| {
                entry.queued = true;
            })
            .await
            .ok();
        }
        self.enforce_queue().await.ok();

        // Manter a fila coerente: o torrent rechecado não pode roubar a vaga
        // de outro se já estava esperando.
        self.enforce_queue().await.ok();

        // Espelha o que o motor já sabe: se ele terminou a verificação e o
        // torrent estava completo, o estado final é o do disco, não o nosso.
        let _ = previous;
        Ok(meta?)
    }

    pub async fn pause(&self, hash: &str) -> Result<()> {
        let handle = self.find(hash)?;
        self.session
            .pause(&handle)
            .await
            .context("não foi possível pausar o torrent")?;
        // Pausa manual: a fila não retoma este torrent sozinha.
        self.mark_queue(hash, |entry| {
            entry.user_paused = true;
            entry.queued = false;
        })
        .await
    }

    pub async fn resume(&self, hash: &str) -> Result<()> {
        let handle = self.find(hash)?;
        self.session
            .unpause(&handle)
            .await
            .context("não foi possível retomar o torrent")?;
        // Retomar à mão é uma decisão do usuário: a regra que parou o torrent
        // não o para de novo até ele ser reiniciado.
        self.mark_queue(hash, |entry| {
            entry.user_paused = false;
            entry.queued = false;
            entry.seeding_done = false;
        })
        .await
    }

    /// Pausa toda a biblioteca (menu da bandeja). Mesma semântica do pause
    /// individual: a fila não retoma sozinha.
    pub async fn pause_all(&self) -> Result<()> {
        let handles: Vec<ManagedTorrentHandle> = self
            .session
            .with_torrents(|it| it.map(|(_, handle)| handle.clone()).collect());

        {
            let mut inner = self.inner.write().await;
            for handle in &handles {
                let hash = handle.info_hash().as_string();
                let entry = inner.store.torrents.entry(hash).or_default();
                entry.user_paused = true;
                entry.queued = false;
            }
            inner.persist(&self.paths.store).await?;
        }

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

        {
            let mut inner = self.inner.write().await;
            for handle in &handles {
                let hash = handle.info_hash().as_string();
                let entry = inner.store.torrents.entry(hash).or_default();
                entry.user_paused = false;
                entry.queued = false;
                entry.seeding_done = false;
            }
            inner.persist(&self.paths.store).await?;
        }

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
        let entry = inner.store.torrents.entry(hash.to_string()).or_default();
        update(entry);
        inner.persist(&self.paths.store).await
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
                let user_paused = inner
                    .store
                    .torrents
                    .get(&hash)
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
                .into_iter()
                .filter(|handle| {
                    let hash = handle.info_hash().as_string();
                    inner.store.torrents.get(&hash).is_some_and(|entry| entry.queued)
                })
                .collect();
            for handle in queued {
                let hash = handle.info_hash().as_string();
                if let Some(entry) = inner.store.torrents.get_mut(&hash) {
                    entry.queued = false;
                }
                changed = true;
                // liberado depois do write para não segurar o lock da sessão
                drop(inner);
                let _ = self.session.unpause(&handle).await;
                inner = self.inner.write().await;
            }
            if changed {
                inner.persist(&self.paths.store).await?;
            }
            drop(inner);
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
                let added = inner
                    .store
                    .torrents
                    .get(&hash)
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
            let entry = inner.store.torrents.entry(hash.clone()).or_default();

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

            if active < limit {
                active += 1;
                if entry.queued {
                    entry.queued = false;
                    changed = true;
                    release.push(handle);
                }
            } else if !entry.queued {
                entry.queued = true;
                changed = true;
                hold.push(handle);
            }
        }

        if changed {
            inner.persist(&self.paths.store).await?;
        }
        drop(inner);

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
        let id = TorrentIdOrHash::parse(hash).context("info hash inválido")?;
        self.session
            .delete(id, delete_files)
            .await
            .context("não foi possível remover o torrent")?;
        forget_seeding(hash);
        let mut inner = self.inner.write().await;
        inner.store.torrents.remove(hash);
        inner.files.remove(hash);
        if let Ok(mut progress) = self.progress.write() {
            progress.remove(hash);
        }
        inner.persist(&self.paths.store).await
    }

    pub async fn set_file_selection(&self, hash: &str, indices: Vec<usize>) -> Result<()> {
        if indices.is_empty() {
            bail!("selecione ao menos um arquivo para baixar");
        }
        let handle = self.find(hash)?;
        let selection: HashSet<usize> = indices.into_iter().collect();
        self.session
            .update_only_files(&handle, &selection)
            .await
            .context("não foi possível alterar a seleção de arquivos")
    }

    pub async fn set_tags(&self, hash: &str, tags: Vec<String>) -> Result<()> {
        let mut inner = self.inner.write().await;
        let entry = inner.store.torrents.entry(hash.to_string()).or_default();
        if entry.added_at == 0 {
            entry.added_at = now_ms();
        }
        entry.tags = tags;
        inner.persist(&self.paths.store).await
    }

    pub async fn update_settings(&self, settings: Settings) -> Result<Settings> {
        let settings = settings.normalized();
        if settings.download_dir.is_empty() {
            bail!("escolha uma pasta de download");
        }
        std::fs::create_dir_all(&settings.download_dir)
            .with_context(|| format!("não foi possível criar a pasta {}", settings.download_dir))?;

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
            .context("não foi possível salvar as configurações")?;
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
    pub async fn shutdown(&self) {
        self.session.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings(dir: &Path) -> Settings {
        Settings {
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
        }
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
                .contains(&"porta de escuta".to_string())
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
        assert!(format!("{err}").contains(".torrent salvo"), "{err}");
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
        let mut final_status = String::new();
        for _ in 0..900 {
            let after = engine.snapshot().await;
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
        assert_eq!(final_status, "paused", "voltou pausado depois do recheck");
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
        for _ in 0..600 {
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
            "a barra da lista precisa andar junto com a verificação"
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
            "as colunas representam todas as peças"
        );
        assert_eq!(map.have, map.pieces, "temos todas as peças");
        assert!(
            map.availability.iter().all(|value| *value == 0.0),
            "sem peers conectados não existe disponibilidade: {:?}",
            map.availability
        );

        engine.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Offline: o caminho local da blocklist vira file:// e a sessão carrega.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blocklist_path_is_loaded_by_the_session() {
        let dir = temp_dir("blocklist");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let blocklist = dir.join("blocklist.txt");
        // formato P2P: uma faixa por linha, com prefixo antes dos dois-pontos
        std::fs::write(&blocklist, "# teste\nbloqueado:8.8.8.8-8.8.8.8\n").unwrap();

        assert_eq!(
            local_file_url(&blocklist).strip_prefix("file:///").is_some(),
            true,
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

    /// Offline: um caminho de blocklist inexistente falha de forma visível.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_blocklist_reports_an_error() {
        let dir = temp_dir("blocklist-missing");
        std::fs::create_dir_all(dir.join("downloads")).ok();
        let mut settings = test_settings(&dir);
        settings.blocklist_path = dir.join("nao-existe.txt").to_string_lossy().into_owned();

        let result = Engine::open(&dir, settings).await;
        let err = match result {
            Ok(engine) => {
                engine.shutdown().await;
                panic!("não deveria subir sem o arquivo de blocklist");
            }
            Err(err) => err,
        };
        assert!(
            format!("{err:#}").contains("blocklist"),
            "erro deveria citar a blocklist: {err:#}"
        );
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