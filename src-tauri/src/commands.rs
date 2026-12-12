use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::RwLock;

use crate::engine::{
    error_status, starting_status, Engine, GlobalStats, Settings, Snapshot, TorrentDetails,
    TorrentPreview, TorrentView,
};
use crate::sources::{parse_sources, TorrentSource};
use crate::locale::tr;

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: Option<String>,
}

#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// A interface avisa o idioma atual; bandeja e notificações nativas seguem.
#[tauri::command]
pub async fn set_language(app: AppHandle, locale: String) {
    crate::locale::set(&locale);
    crate::tray::localize(&app);
    emit_snapshot(&app).await;
}

/// Tema resolvido ('dark' | 'light') para o que o React não pinta: a cor de
/// fundo da janela (o WebView2 mostra isso antes do primeiro frame e em
/// redimensionamento) e o `prefers-color-scheme` que os plugins herdam.
/// A janela é sem moldura, então não há barra nativa a recolorir.
#[tauri::command]
pub fn set_theme(app: AppHandle, theme: String) {
    let light = theme == "light";
    let native = if light {
        tauri::Theme::Light
    } else {
        tauri::Theme::Dark
    };
    let background = if light {
        tauri::window::Color(233, 235, 242, 255)
    } else {
        tauri::window::Color(11, 13, 17, 255)
    };
    for window in app.webview_windows().values() {
        let _ = window.set_theme(Some(native));
        let _ = window.set_background_color(Some(background));
    }
}

/// A janela nasce oculta para o WebView2 não piscar branco. O frontend chama
/// isto quando o primeiro frame já foi pintado.
#[tauri::command]
pub fn frontend_ready(app: AppHandle) {
    crate::mark_frontend_ready(&app);
}

/// Fontes (magnet/.torrent) entregues pelo sistema (arrastar-e-soltar, "abrir com", CLI),
/// mantidas até a interface consumir.
pub type PendingSources = RwLock<Vec<TorrentSource>>;

pub struct AppState {
    engine: RwLock<Option<Arc<Engine>>>,
    startup_error: RwLock<Option<String>>,
    settings: RwLock<Settings>,
    /// Só uma operação pode (re)construir o motor por vez.
    lifecycle: tokio::sync::Mutex<()>,
    /// Compartilhado com o gancho de argumentos do SO.
    pending: Arc<PendingSources>,
}

impl AppState {
    pub fn new(settings: Settings) -> Self {
        Self {
            engine: RwLock::new(None),
            startup_error: RwLock::new(None),
            settings: RwLock::new(settings),
            lifecycle: tokio::sync::Mutex::new(()),
            pending: Arc::new(RwLock::new(Vec::new())),
        }
    }

    pub async fn push_sources(&self, app: &AppHandle, sources: Vec<TorrentSource>) {
        if sources.is_empty() {
            return;
        }
        {
            let mut pending = self.pending.write().await;
            for source in sources {
                if !pending.contains(&source) {
                    pending.push(source);
                }
            }
        }
        let current = self.pending.read().await.clone();
        let _ = app.emit("engine:pending-sources", current);
    }

    pub async fn start_engine(
        &self,
        app: &tauri::AppHandle,
        settings: Settings,
    ) -> Result<(), String> {
        let _guard = self.lifecycle.lock().await;
        *self.settings.write().await = settings.clone();
        match Engine::init(app, settings).await {
            Ok(engine) => {
                self.set_engine(Arc::new(engine)).await;
                *self.startup_error.write().await = None;
                Ok(())
            }
            Err(err) => {
                let text = format!("{err:#}");
                tracing::error!("falha ao iniciar o motor: {text}");
                *self.startup_error.write().await = Some(text.clone());
                Err(text)
            }
        }
    }

    pub fn close_to_tray(&self) -> bool {
        self.settings
            .try_read()
            .map(|settings| settings.close_to_tray)
            .unwrap_or(false)
    }

    pub async fn sync_tray_setting(&self, enabled: bool) {
        self.settings.write().await.close_to_tray = enabled;
    }

    pub async fn apply_live_settings(&self, max_active_downloads: u32) -> Result<Snapshot, String> {
        if let Some(engine) = self.engine().await {
            engine
                .apply_live_settings(max_active_downloads)
                .await
                .map_err(|err| format!("{err:#}"))?;
        }
        {
            let mut settings = self.settings.write().await;
            settings.max_active_downloads = max_active_downloads;
        }
        Ok(self.snapshot().await)
    }

    /// Pausa ou retoma a biblioteca inteira (menu da bandeja).
    pub async fn set_all_paused(&self, paused: bool) -> Result<Snapshot, String> {
        if let Some(engine) = self.engine().await {
            if paused {
                engine.pause_all().await.map_err(message)?;
            } else {
                engine.resume_all().await.map_err(message)?;
            }
        }
        Ok(self.snapshot().await)
    }

    /// Troca um dos limites globais de velocidade sem reiniciar o motor.
    pub async fn set_speed_limits(
        &self,
        download: Option<u32>,
        upload: Option<u32>,
    ) -> Result<Snapshot, String> {
        let engine = engine_or_err(self).await?;
        let mut settings = engine.saved_settings().await;
        if let Some(value) = download {
            settings.max_download_speed = value;
        }
        if let Some(value) = upload {
            settings.max_upload_speed = value;
        }
        let saved = engine.update_settings(settings).await.map_err(message)?;
        *self.settings.write().await = saved;
        Ok(self.snapshot().await)
    }

    /// Reinicia o motor mantendo as configurações salvas.
    ///
    /// A ordem importa: o motor antigo **para antes** de o novo abrir. Os
    /// dois escrevem na mesma pasta de sessão (persistência, fastresume,
    /// `.torrent` salvos) e no mesmo store; com o novo subindo primeiro, eles
    /// conviviam por mais de um segundo e podiam ler um estado pela metade.
    /// Se o motor novo não subir, o antigo é reaberto — sair do motor para
    /// não ter motor nenhum é pior do que o motivo do restart.
    pub async fn restart_engine(&self, app: &tauri::AppHandle) -> Result<u16, String> {
        let _guard = self.lifecycle.lock().await;
        let current = self.engine().await;
        let settings = match current.as_ref() {
            Some(engine) => engine.saved_settings().await,
            None => self.settings.read().await.clone(),
        };

        if let Some(old) = current {
            old.shutdown().await;
            *self.engine.write().await = None;
        }

        match Engine::init(app, settings.clone()).await {
            Ok(fresh) => {
                let port = fresh.port().await;
                self.set_engine(Arc::new(fresh)).await;
                Ok(port)
            }
            Err(err) => {
                let text = format!("{err:#}");
                tracing::error!("falha ao reiniciar o motor: {text}");
                match Engine::init(app, settings).await {
                    Ok(fallback) => {
                        tracing::warn!("motor antigo reaberto com as configurações anteriores");
                        *self.startup_error.write().await = Some(text.clone());
                        self.set_engine(Arc::new(fallback)).await;
                        Err(text)
                    }
                    Err(again) => {
                        let combined = format!("{text}; ao reabrir: {again:#}");
                        tracing::error!("motor não voltou: {combined}");
                        *self.startup_error.write().await = Some(combined.clone());
                        Err(combined)
                    }
                }
            }
        }
    }

    pub async fn set_engine(&self, engine: Arc<Engine>) {
        *self.engine.write().await = Some(engine);
        *self.startup_error.write().await = None;
    }

    pub async fn engine(&self) -> Option<Arc<Engine>> {
        self.engine.read().await.clone()
    }

    /// Mesmo que `engine()`, mas sem `await`: existe para a saída do app, onde
    /// o runtime pode já estar sendo desmontado e uma tarefa nunca mais roda.
    pub fn engine_now(&self) -> Option<Arc<Engine>> {
        self.engine.blocking_read().clone()
    }

    pub async fn snapshot(&self) -> Snapshot {
        if let Some(engine) = self.engine().await {
            return engine.snapshot().await;
        }

        let error = self.startup_error.read().await.clone();
        let settings = self.settings.read().await.clone();

        Snapshot {
            engine: match error {
                Some(message) => error_status(message),
                None => starting_status(),
            },
            torrents: Vec::new(),
            stats: GlobalStats::default(),
            settings,
            pending_restart: Vec::new(),
        }
    }
}

pub async fn emit_snapshot(app: &AppHandle) {
    let snapshot = app.state::<AppState>().snapshot().await;
    crate::tray::sync(app, Some(&snapshot));
    if let Err(err) = app.emit("engine:snapshot", &snapshot) {
        tracing::debug!("falha ao emitir snapshot: {err}");
    }
}

fn message(err: anyhow::Error) -> String {
    format!("{err:#}")
}

async fn engine_or_err(state: &AppState) -> Result<Arc<Engine>, String> {
    state
        .engine()
        .await
        .ok_or_else(|| tr("the torrent engine is not ready yet", "o motor de torrents ainda não está pronto").to_string())
}

#[tauri::command]
pub async fn get_snapshot(state: State<'_, AppState>) -> Result<Snapshot, String> {
    Ok(state.snapshot().await)
}

#[tauri::command]
pub async fn get_torrent_details(
    state: State<'_, AppState>,
    info_hash: String,
) -> Result<TorrentDetails, String> {
    let engine = engine_or_err(&state).await?;
    engine.details(&info_hash).await.map_err(message)
}

#[tauri::command]
pub async fn add_magnet(
    app: AppHandle,
    state: State<'_, AppState>,
    magnet: String,
) -> Result<TorrentView, String> {
    let engine = engine_or_err(&state).await?;
    let torrent = engine.add_magnet(&magnet).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(torrent)
}

#[tauri::command]
pub async fn add_torrent_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<TorrentView, String> {
    let engine = engine_or_err(&state).await?;
    let torrent = engine.add_torrent_file(&path).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(torrent)
}

#[tauri::command]
pub async fn preview_torrent(
    state: State<'_, AppState>,
    kind: String,
    source: String,
) -> Result<TorrentPreview, String> {
    let engine = engine_or_err(&state).await?;
    engine.preview(&kind, &source).await.map_err(message)
}

#[tauri::command]
pub async fn add_torrent_selected(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
    source: String,
    output_folder: String,
    only_files: Option<Vec<usize>>,
    start: bool,
) -> Result<TorrentView, String> {
    let engine = engine_or_err(&state).await?;
    let torrent = engine
        .add_selected(&kind, &source, &output_folder, only_files, start)
        .await
        .map_err(message)?;
    emit_snapshot(&app).await;
    Ok(torrent)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecheckReport {
    pub folder: String,
    pub total_bytes: u64,
    pub present_bytes: u64,
    pub missing: Vec<String>,
    pub incomplete: Vec<String>,
}

#[tauri::command]
pub async fn recheck_torrent(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
) -> Result<RecheckReport, String> {
    let engine = engine_or_err(&state).await?;
    let preview = engine.recheck(&info_hash).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(RecheckReport {
        folder: preview.folder.to_string_lossy().into_owned(),
        total_bytes: preview.total_bytes,
        present_bytes: preview.present_bytes,
        missing: preview.missing,
        incomplete: preview.incomplete,
    })
}

#[tauri::command]
pub async fn pause_torrent(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine.pause(&info_hash).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn resume_torrent(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine.resume(&info_hash).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn force_start_torrent(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine.force_start(&info_hash).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn remove_torrent(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
    delete_files: bool,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine.remove(&info_hash, delete_files).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn set_file_selection(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
    file_indices: Vec<usize>,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine
        .set_file_selection(&info_hash, file_indices)
        .await
        .map_err(message)?;
    emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn set_tags(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
    tags: Vec<String>,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine.set_tags(&info_hash, tags).await.map_err(message)?;
    emit_snapshot(&app).await;
    Ok(())
}


#[tauri::command]
pub async fn set_seeding_rules(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
    ratio: f64,
    minutes: u32,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine
        .set_seeding_rules(&info_hash, ratio, minutes)
        .await
        .map_err(message)?;
    emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn move_torrent(
    app: AppHandle,
    state: State<'_, AppState>,
    info_hash: String,
    destination: String,
) -> Result<Snapshot, String> {
    let engine = engine_or_err(&state).await?;
    engine
        .move_torrent(&info_hash, std::path::Path::new(&destination))
        .await
        .map_err(message)?;
    let snapshot = state.snapshot().await;
    emit_snapshot(&app).await;
    Ok(snapshot)
}

#[tauri::command]
pub async fn export_torrent(
    state: State<'_, AppState>,
    info_hash: String,
    path: String,
) -> Result<(), String> {
    let engine = engine_or_err(&state).await?;
    engine
        .export_torrent(&info_hash, std::path::Path::new(&path))
        .await
        .map_err(message)
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    link: State<'_, crate::link::LinkManager>,
    settings: Settings,
    restart: Option<bool>,
) -> Result<Snapshot, String> {
    let engine = engine_or_err(&state).await?;
    let saved = engine.update_settings(settings).await.map_err(message)?;
    // Limite novo pode valer já: quem estourou o ratio para na hora.
    engine.enforce_seed_limits().await.map_err(message)?;
    if restart.unwrap_or(false) {
        state
            .restart_engine(&app)
            .await
            .map_err(|err| {
                trf!(
                    "settings saved, but the engine did not restart: {err}",
                    "configurações salvas, mas o motor não reiniciou: {err}"
                )
            })?;
    }
    let close_to_tray = saved.close_to_tray;
    *state.settings.write().await = saved.clone();
    state.sync_tray_setting(close_to_tray).await;
    let _ = link.apply(app.clone(), &saved).await;
    let snapshot = state.snapshot().await;
    emit_snapshot(&app).await;
    Ok(snapshot)
}

#[tauri::command]
pub async fn restart_engine(app: AppHandle, state: State<'_, AppState>) -> Result<Snapshot, String> {
    state.restart_engine(&app).await?;
    let snapshot = state.snapshot().await;
    emit_snapshot(&app).await;
    Ok(snapshot)
}

#[tauri::command]
pub async fn apply_live_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    max_active_downloads: u32,
) -> Result<Snapshot, String> {
    let snapshot = state.apply_live_settings(max_active_downloads).await?;
    emit_snapshot(&app).await;
    Ok(snapshot)
}

/// Limites globais aplicados na hora, pela pílula de velocidade da barra.
/// `None` deixa o outro sentido como está — a UI manda os dois de uma vez.
#[tauri::command]
pub async fn set_speed_limits(
    app: AppHandle,
    state: State<'_, AppState>,
    download: Option<u32>,
    upload: Option<u32>,
) -> Result<Snapshot, String> {
    let snapshot = state.set_speed_limits(download, upload).await?;
    emit_snapshot(&app).await;
    Ok(snapshot)
}

#[tauri::command]
pub async fn open_external_url(url: String) -> Result<(), String> {
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_link_status(
    state: State<'_, AppState>,
    link: State<'_, crate::link::LinkManager>,
) -> Result<crate::link::LinkStatus, String> {
    let settings = state.settings.read().await.clone();
    Ok(link.status(&settings).await)
}

#[tauri::command]
pub async fn check_app_update(_app: AppHandle) -> Result<AppUpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();

    let client = reqwest::Client::builder()
        .user_agent("SweetTorrent")
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| e.to_string())?;

    let resp = client
        .get("https://api.github.com/repos/vstedile11/SweetTorrent/releases/latest")
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(_) => {
            return Ok(AppUpdateInfo {
                current_version: current.clone(),
                latest_version: current,
                update_available: false,
                release_url: Some(
                    "https://github.com/vstedile11/SweetTorrent/releases".to_string(),
                ),
            });
        }
    };

    if !resp.status().is_success() {
        return Ok(AppUpdateInfo {
            current_version: current.clone(),
            latest_version: current,
            update_available: false,
            release_url: Some("https://github.com/vstedile11/SweetTorrent/releases".to_string()),
        });
    }

    let json: serde_json::Value = match resp.json().await {
        Ok(j) => j,
        Err(_) => {
            return Ok(AppUpdateInfo {
                current_version: current.clone(),
                latest_version: current,
                update_available: false,
                release_url: Some("https://github.com/vstedile11/SweetTorrent/releases".to_string()),
            });
        }
    };
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    fn norm(s: &str) -> String {
        s.trim()
            .trim_start_matches('v')
            .trim_start_matches('V')
            .to_string()
    }
    let latest_clean = norm(&tag);
    let current_clean = norm(&current);

    let update_available =
        match (semver::Version::parse(&current_clean), semver::Version::parse(&latest_clean)) {
            (Ok(c), Ok(l)) => l > c,
            _ => !latest_clean.is_empty() && latest_clean != current_clean,
        };

    Ok(AppUpdateInfo {
        current_version: current,
        latest_version: if latest_clean.is_empty() {
            current_clean
        } else {
            latest_clean
        },
        update_available,
        release_url: html_url.or_else(|| {
            Some("https://github.com/vstedile11/SweetTorrent/releases".to_string())
        }),
    })
}

#[tauri::command]
pub async fn get_pending_sources(state: State<'_, AppState>) -> Result<Vec<TorrentSource>, String> {
    Ok(state.pending.read().await.clone())
}

#[tauri::command]
pub async fn clear_pending_sources(state: State<'_, AppState>) -> Result<(), String> {
    state.pending.write().await.clear();
    Ok(())
}

#[tauri::command]
pub async fn push_sources(
    app: AppHandle,
    state: State<'_, AppState>,
    sources: Vec<String>,
) -> Result<Vec<TorrentSource>, String> {
    let parsed = parse_sources(sources);
    state.push_sources(&app, parsed.clone()).await;
    Ok(parsed)
}