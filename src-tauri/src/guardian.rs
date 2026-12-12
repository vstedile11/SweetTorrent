//! IP Guardian — só o mecanismo.
//!
//! O app não tem mais interface nem comando IPC de IP Guardian: quem configura
//! é o plugin (`plugins/ip-guardian`), pela API `sweet.guardian.*`. Aqui fica o
//! enforcement: monitorar a interface, amarrar o motor ao IP do túnel e pausar
//! tudo quando o túnel cai.
//!
//! O estado mora em `guardian.json` e o watcher roda desde o boot, então a
//! proteção não depende de iframe vivo (o navegador estrangula timers de
//! iframe escondido). Se o plugin for desativado pela tela de plugins, a guarda
//! é liberada; se a pasta do plugin sumir sem desativação, o estado persistido
//! continua valendo — sumir com o plugin não pode vazar o IP.
//!
//! Bind no Windows é por IP de origem (SO_BINDTODEVICE não existe na API do
//! motor): com a guarda ligada, listen + saídas TCP + trackers HTTP nascem
//! amarrados ao IP do túnel. Caiu o túnel, nada roteia pela placa física.

use std::net::IpAddr;
use std::path::PathBuf;
use parking_lot::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::AppState;
use crate::locale::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuardianMode {
    /// Só funciona na interface escolhida; se cair, pausa tudo na hora.
    Strict,
    /// Não pausa: avisa com destaque quando a interface protegida some.
    Alert,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct GuardianConfig {
    pub enabled: bool,
    /// Nome amigável do adaptador (ex.: "WARP", "tun01", "VPN").
    pub device: String,
    pub mode: GuardianMode,
    /// Desliga recursos que expõem fora do túnel enquanto a guarda estiver ligada.
    pub disable_upnp: bool,
    pub disable_lsd: bool,
    pub disable_dht: bool,
    /// Plugin que ativou a guarda; desativar o plugin libera a guarda.
    pub activated_by: Option<String>,
}

impl Default for GuardianConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            device: String::new(),
            mode: GuardianMode::Strict,
            disable_upnp: true,
            disable_lsd: true,
            disable_dht: false,
            activated_by: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardianEvent {
    pub at: u64,
    pub text: String,
    pub level: String, // info | warn | ok
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardianRuntime {
    pub up: bool,
    pub ip: Option<String>,
    /// Último IP visto no túnel: com a guarda ligada e o túnel fora, o motor
    /// renasce amarrado a ele — as sockets falham em vez de vazar.
    pub last_ip: Option<String>,
    /// Hashes que a guarda pausou (para retomar só esses quando o túnel volta).
    pub paused_by_guard: Vec<String>,
    /// Quantas vezes `paused_by_guard` foi reescrito. Uma pausa pode levar
    /// segundos (snapshot + pause por torrent) e, nesse meio-tempo, o outro
    /// tick pode já ter reiniciado o motor e fechado o ciclo; a geração impede
    /// que a decisão velha grave por cima da nova.
    pub generation: u64,
    pub events: Vec<GuardianEvent>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardianStatus {
    pub config: GuardianConfig,
    pub up: bool,
    pub ip: Option<String>,
    pub paused_count: usize,
    pub events: Vec<GuardianEvent>,
}

pub const EVENTS_MAX: usize = 12;

static CONFIG: RwLock<Option<GuardianConfig>> = RwLock::new(None);
static RUNTIME: RwLock<GuardianRuntime> = RwLock::new(GuardianRuntime {
    up: false,
    ip: None,
    last_ip: None,
    paused_by_guard: Vec::new(),
    generation: 0,
    events: Vec::new(),
});
static FILE: OnceLockPath = OnceLockPath::new();

/// PathBuf num OnceLock simples (evita std::sync::OnceLock<...> com Debug exigido).
struct OnceLockPath(std::sync::OnceLock<PathBuf>);
impl OnceLockPath {
    const fn new() -> Self {
        Self(std::sync::OnceLock::new())
    }
    fn set(&self, path: PathBuf) {
        let _ = self.0.set(path);
    }
    fn path(&self) -> Option<PathBuf> {
        self.0.get().cloned()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn init(config_dir: &PathBuf) {
    FILE.set(config_dir.join("guardian.json"));
    let loaded = FILE
        .path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<GuardianConfig>(&text).ok())
        .unwrap_or_default();
    *CONFIG.write() = Some(loaded);
}

pub fn config() -> GuardianConfig {
    CONFIG.read().clone().unwrap_or_default()
}

fn push_event(text: String, level: &str) {
    let mut runtime = RUNTIME.write();
    runtime.events.push(GuardianEvent {
        at: now_ms(),
        text,
        level: level.to_string(),
    });
    if runtime.events.len() > EVENTS_MAX {
        let excess = runtime.events.len() - EVENTS_MAX;
        runtime.events.drain(0..excess);
    }
}

pub fn status() -> GuardianStatus {
    let runtime = RUNTIME.read();
    GuardianStatus {
        config: config(),
        up: runtime.up,
        ip: runtime.ip.clone(),
        paused_count: runtime.paused_by_guard.len(),
        events: runtime.events.clone(),
    }
}

/// IP ao qual o motor deve nascer amarrado (listen + saídas). None = sem bind.
/// Com a guarda ligada mas o túnel fora, usa o último IP conhecido: as sockets
/// falham em vez de vazar pela rede comum — esse é o ponto.
pub fn engine_binding() -> Option<IpAddr> {
    let cfg = config();
    if !cfg.enabled || cfg.device.trim().is_empty() {
        return None;
    }
    let runtime = RUNTIME.read();
    let text = runtime.ip.as_ref().or(runtime.last_ip.as_ref())?;
    text.parse().ok()
}

/// Recursos que a guarda força desligados enquanto estiver ativa.
pub fn forces() -> (bool, bool, bool) {
    let cfg = config();
    if !cfg.enabled {
        return (false, false, false);
    }
    (cfg.disable_upnp, cfg.disable_lsd, cfg.disable_dht)
}

pub fn set_config(cfg: GuardianConfig) {
    let previous = config();
    *CONFIG.write() = Some(cfg.clone());
    if let Some(path) = FILE.path() {
        if let Ok(text) = serde_json::to_string_pretty(&cfg) {
            let _ = std::fs::write(path, text);
        }
    }
    if cfg.enabled != previous.enabled || cfg.device != previous.device {
        push_event(
            if cfg.enabled {
                // A linha de evento entra num histórico que sobrevive à troca de
                // idioma: fica em inglês para não virar meia frase depois.
                format!("guard enabled ({}), mode {:?}", cfg.device, cfg.mode)
            } else {
                "guard disabled".to_string()
            },
            if cfg.enabled { "ok" } else { "warn" },
        );
    }
}

/// Interfaces de rede que podem servir de túnel: nome amigável + IPv4.
pub fn interfaces() -> Vec<InterfaceInfo> {
    let adapters = match ipconfig::get_adapters() {
        Ok(adapters) => adapters,
        Err(_) => return Vec::new(),
    };
    adapters
        .iter()
        .filter_map(|adapter| {
            let ipv4 = adapter
                .ip_addresses()
                .iter()
                .find_map(|ip| match ip {
                    IpAddr::V4(v4) => Some(*v4),
                    _ => None,
                })?;
            Some(InterfaceInfo {
                name: adapter.friendly_name().to_string(),
                ip: ipv4.to_string(),
                kind: format!("{:?}", adapter.if_type()),
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterfaceInfo {
    pub name: String,
    pub ip: String,
    pub kind: String,
}

fn find_tunnel_ip(device: &str) -> Option<IpAddr> {
    let wanted = device.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    interfaces()
        .into_iter()
        .find(|iface| iface.name.to_lowercase() == wanted)
        .and_then(|iface| iface.ip.parse().ok())
}

/// Um passo do monitor: detecta túnel, aplica kill-switch e recupera.
async fn tick(app: &AppHandle) {
    let cfg = config();
    let found = cfg.enabled.then(|| find_tunnel_ip(&cfg.device)).flatten();

    let (was_up, was_ip, paused) = {
        let runtime = RUNTIME.read();
        (runtime.up, runtime.ip.clone(), runtime.paused_by_guard.clone())
    };
    let is_up = found.is_some();
    let ip_text = found.map(|ip| ip.to_string());

    // estado cru primeiro
    {
        let mut runtime = RUNTIME.write();
        runtime.up = is_up;
        runtime.ip = ip_text.clone();
        if ip_text.is_some() {
            runtime.last_ip = ip_text.clone();
        }
    }

    if !cfg.enabled {
        if !paused.is_empty() {
            // guarda foi desligada: devolve o que ela pausou
            resume_all(app, &paused).await;
            let mut runtime = RUNTIME.write();
            runtime.paused_by_guard.clear();
        }
        return;
    }

    let lost = was_up && !is_up;
    let regained = !was_up && is_up;
    let changed_ip = is_up && was_up && ip_text != was_ip;

    if lost || changed_ip {
        let text = if changed_ip {
            format!("tunnel IP changed ({} → {})", was_ip.unwrap_or_default(), ip_text.clone().unwrap_or_default())
        } else {
            format!("tunnel {} disconnected", cfg.device)
        };
        push_event(text.clone(), "warn");
        if cfg.mode == GuardianMode::Strict {
            // A pausa é registrada antes do restart: o motor novo substitui o
            // antigo, mas quem manda em "o que a guarda pausou" é este estado.
            let generation = RUNTIME.read().generation;
            let paused_now = pause_all(app).await;
            let mut runtime = RUNTIME.write();
            if runtime.paused_by_guard.is_empty() && runtime.generation == generation {
                runtime.paused_by_guard = paused_now;
                runtime.generation += 1;
            }
            let _ = app.emit(
                "plugins:notify",
                serde_json::json!({
                    "plugin": "IP Guardian",
                    "title": tr("IP Guardian paused traffic", "Tráfego pausado pelo IP Guardian"),
                    "body": trf!(
                        "{text} — downloads and uploads paused; no fallback to the regular network.",
                        "{text} — downloads e uploads pausados; sem fallback para a rede comum."
                    ),
                }),
            );
        } else {
            let _ = app.emit(
                "plugins:notify",
                serde_json::json!({
                    "plugin": "IP Guardian",
                    "title": tr("Tunnel is offline", "Túnel fora do ar"),
                    "body": trf!(
                        "{text} (Alert mode: nothing was paused)",
                        "{text} (Modo Alerta: nada foi pausado)"
                    ),
                }),
            );
        }
        // rebind: motor renasce amarrado ao novo estado
        let _ = app.state::<AppState>().restart_engine(app).await;
    }

    // guarda estrita ligada com o túnel já caído (ex.: boot sem VPN): pausa na
    // hora, mesmo sem "transição" — senão o motor sairia solto pelo Wi-Fi
    if cfg.enabled && cfg.mode == GuardianMode::Strict && !is_up && paused.is_empty() && !lost {
        let generation = RUNTIME.read().generation;
        let paused_now = pause_all(app).await;
        let paused_something = {
            let mut runtime = RUNTIME.write();
            if runtime.generation != generation {
                // outro ciclo já decidiu enquanto pausávamos
                false
            } else {
                runtime.paused_by_guard = paused_now;
                runtime.generation += 1;
                !runtime.paused_by_guard.is_empty()
            }
        };
        // push_event pega RUNTIME de novo: nunca chame segurando o guard.
        if paused_something {
            push_event("tunnel down at activation — traffic paused".to_string(), "warn");
        }
        // O motor nasce de novo amarrado (ou não) à interface: o restart é o
        // mesmo dos dois lados, só depois de decidir o que fica pausado.
        let _ = app.state::<AppState>().restart_engine(app).await;
    }

    if regained {
        push_event(format!("tunnel {} back up", cfg.device), "ok");
        // O novo motor lê o store do disco; as pausas da guarda zeraam aqui.
        {
            let mut runtime = RUNTIME.write();
            runtime.paused_by_guard.clear();
            runtime.generation += 1;
        }
        let _ = app.state::<AppState>().restart_engine(app).await;
        if !paused.is_empty() {
            resume_all(app, &paused).await;
        }
        let _ = app.emit(
            "plugins:notify",
            serde_json::json!({
                "plugin": "IP Guardian",
                "title": tr("Protected interface is back", "Interface protegida de volta"),
                "body": trf!(
                    "{what} resumed by IP Guardian.",
                    "{what} retomado pelo IP Guardian.",
                    what = if cfg.mode == GuardianMode::Strict {
                        tr("Traffic", "Tráfego")
                    } else {
                        tr("Monitoring", "Monitoramento")
                    }
                ),
            }),
        );
    }
}

async fn pause_all(app: &AppHandle) -> Vec<String> {
    let Some(engine) = app.state::<AppState>().engine().await else {
        return Vec::new();
    };
    let snapshot = engine.snapshot().await;
    let mut paused = Vec::new();
    for torrent in snapshot.torrents {
        if torrent.user_paused || torrent.status == "paused" || torrent.status == "error" {
            continue;
        }
        // `pause_quietly`: a guarda retoma o que ela mesma pausou, então isso
        // não pode virar "pausa do usuário" (com o túnel fora do ar logo no
        // boot, esses torrents ficariam pausados para sempre).
        if engine.pause_quietly(&torrent.info_hash).await.is_ok() {
            paused.push(torrent.info_hash);
        }
    }
    paused
}

async fn resume_all(app: &AppHandle, hashes: &[String]) {
    let Some(engine) = app.state::<AppState>().engine().await else {
        return;
    };
    for hash in hashes {
        let _ = engine.resume(hash).await;
    }
}

pub fn spawn_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tick(&app).await;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
}

/* ── API usada apenas pelo plugin (`network:guard`) ─────────────────── */

/// Limites defensivos: nada de nome de dispositivo gigante ou modo inventado.
fn sanitize(cfg: GuardianConfig) -> GuardianConfig {
    GuardianConfig {
        enabled: cfg.enabled,
        device: cfg.device.trim().chars().take(64).collect(),
        mode: cfg.mode,
        disable_upnp: cfg.disable_upnp,
        disable_lsd: cfg.disable_lsd,
        disable_dht: cfg.disable_dht,
        activated_by: cfg.activated_by.filter(|p| !p.trim().is_empty()).map(|p| p.chars().take(64).collect()),
    }
}

/// Config vinda do plugin: sanitizada e marcada como ativada por ele.
pub fn set_from_plugin(plugin_id: &str, cfg: GuardianConfig) -> GuardianConfig {
    let mut cfg = sanitize(cfg);
    cfg.activated_by = Some(plugin_id.chars().take(64).collect());
    set_config(cfg.clone());
    cfg
}

/// Plugin desativado → a guarda que ele ativou é liberada (com aviso).
pub async fn release_if_owned_by(app: &AppHandle, plugin_id: &str) {
    let cfg = config();
    if !cfg.enabled || cfg.activated_by.as_deref() != Some(plugin_id) {
        return;
    }
    let paused = RUNTIME.read().paused_by_guard.clone();
    if !paused.is_empty() {
        resume_all(app, &paused).await;
    }
    let mut next = cfg.clone();
    next.enabled = false;
    next.activated_by = None;
    set_config(next);
    RUNTIME.write().paused_by_guard.clear();
    let _ = app.emit(
        "plugins:notify",
        serde_json::json!({
            "plugin": "IP Guardian",
            "title": tr("Guard released", "Guarda liberada"),
            "body": tr(
                "the plugin that turned IP Guardian on was disabled; the engine is back to normal mode.",
                "o plugin que ativou o IP Guardian foi desativado; o motor voltou ao modo normal.",
            ),
        }),
    );
    let _ = app.state::<AppState>().restart_engine(app).await;
}
