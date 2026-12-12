//! Base de plugins do SweetTorrent.
//!
//! Um plugin é uma pasta fora do código do app, com um `plugin.json` e uma
//! interface em HTML/JS. O host (este módulo) descobre, valida, liga e desliga
//! plugins e expõe uma API pequena e explícita — cada método exige uma
//! permissão declarada no manifesto.
//!
//! A interface do plugin roda em um iframe isolado dentro da janela principal
//! (ver `src/components/PluginHost.tsx`); ela nunca fala direto com o Rust:
//! tudo passa por `plugin_call`, e o id do plugin é sempre o de quem chamou,
//! verificado aqui — não o que o plugin diz ser.

pub mod commands;
pub mod store;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::commands::{emit_snapshot, AppState};
use crate::locale::tr;

const LOG_LIMIT: usize = 400;
const STORAGE_VALUE_LIMIT: usize = 256 * 1024;

/// O que um plugin pode pedir. Qualquer outra string no manifesto é erro.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Permission {
    TorrentsRead,
    TorrentsControl,
    TorrentsAdd,
    Storage,
    Notifications,
    UiContribute,
    NetworkGuard,
}

impl Permission {
    fn parse(text: &str) -> Option<Self> {
        Some(match text.trim() {
            "torrents:read" => Self::TorrentsRead,
            "torrents:control" => Self::TorrentsControl,
            "torrents:add" => Self::TorrentsAdd,
            "storage" => Self::Storage,
            "notifications" => Self::Notifications,
            "ui:contribute" => Self::UiContribute,
            "network:guard" => Self::NetworkGuard,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TorrentsRead => "torrents:read",
            Self::TorrentsControl => "torrents:control",
            Self::TorrentsAdd => "torrents:add",
            Self::Storage => "storage",
            Self::Notifications => "notifications",
            Self::UiContribute => "ui:contribute",
            Self::NetworkGuard => "network:guard",
        }
    }

    pub const ALL: [Permission; 7] = [
        Permission::TorrentsRead,
        Permission::TorrentsControl,
        Permission::TorrentsAdd,
        Permission::Storage,
        Permission::Notifications,
        Permission::UiContribute,
        Permission::NetworkGuard,
    ];
}

/// Conteúdo do `plugin.json`. Tudo além de `id` e `name` é opcional.
#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// Página de entrada, relativa à pasta do plugin.
    #[serde(default = "default_ui")]
    pub ui: String,
    #[serde(default)]
    pub permissions: Vec<String>,
}

fn default_ui() -> String {
    "ui/index.html".to_string()
}

/// Plugin instalado. `error` preenchido = pasta encontrada, manifesto inválido.
#[derive(Clone, Debug)]
struct Installed {
    dir: PathBuf,
    manifest: Option<Manifest>,
    permissions: BTreeSet<Permission>,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub enabled: bool,
    pub permissions: Vec<String>,
    pub path: String,
    pub error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub at: u64,
    pub plugin: String,
    pub level: String,
    pub message: String,
}

pub struct Plugins {
    root: PathBuf,
    data_dir: PathBuf,
    state_file: PathBuf,
    installed: std::sync::RwLock<BTreeMap<String, Installed>>,
    enabled: std::sync::RwLock<BTreeSet<String>>,
    logs: std::sync::Mutex<VecDeque<LogLine>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `.staging-*` e `.old-*` só existem durante uma troca de versão; no início
/// do app não há instalação em andamento, então podem ser apagados.
fn cleanup_temp_dirs(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if path.is_dir() && (name.starts_with(".staging-") || name.starts_with(".old-")) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Pasta de plugins: variável de ambiente, depois a pasta do projeto (só em
/// builds de desenvolvimento) e por fim a configuração do usuário.
fn plugin_root(app: &AppHandle) -> PathBuf {
    if let Ok(dir) = std::env::var("SWEETTORRENT_PLUGINS_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir.trim());
        }
    }
    if cfg!(debug_assertions) {
        let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
        if dev.exists() {
            return dev;
        }
    }
    config_dir(app).join("plugins")
}

fn config_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .app_config_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("sweettorrent"))
}

impl Plugins {
    pub fn load(app: &AppHandle) -> Self {
        let config = config_dir(app);
        let root = plugin_root(app);
        // restos de uma instalação interrompida (crash, antivírus) não podem
        // ficar acumulando na pasta de plugins
        cleanup_temp_dirs(&root);
        let manager = Self {
            root,
            data_dir: config.join("plugin-data"),
            state_file: config.join("plugins-state.json"),
            installed: std::sync::RwLock::new(BTreeMap::new()),
            enabled: std::sync::RwLock::new(BTreeSet::new()),
            logs: std::sync::Mutex::new(VecDeque::new()),
        };
        manager.reload();
        manager
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Relê o disco. O que continua ligado continua ligado; plugin novo entra
    /// desligado até o usuário liberar (nada roda sem consentimento).
    pub fn reload(&self) {
        let _ = std::fs::create_dir_all(&self.root);
        let _ = std::fs::create_dir_all(&self.data_dir);

        let mut found = BTreeMap::new();
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&self.root)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    // pastas de instalação em andamento (.staging/.old) não são plugins
                    .filter(|path| {
                        !path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .map(|name| name.starts_with('.'))
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();

        for dir in dirs {
            let manifest_path = dir.join("plugin.json");
            if !manifest_path.exists() {
                continue;
            }
            match read_manifest(&manifest_path) {
                Ok((manifest, permissions)) => {
                    found.insert(
                        manifest.id.clone(),
                        Installed {
                            dir,
                            manifest: Some(manifest),
                            permissions,
                            error: None,
                        },
                    );
                }
                Err(err) => {
                    let id = dir
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "?".to_string());
                    tracing::warn!("plugin inválido em {id}: {err}");
                    found.insert(
                        id.clone(),
                        Installed {
                            dir,
                            manifest: None,
                            permissions: BTreeSet::new(),
                            error: Some(err),
                        },
                    );
                }
            }
        }

        let enabled = self.read_state();
        *self.installed.write().unwrap() = found;
        *self.enabled.write().unwrap() = enabled;
    }

    fn read_state(&self) -> BTreeSet<String> {
        let raw = std::fs::read_to_string(&self.state_file).unwrap_or_default();
        #[derive(Deserialize, Default)]
        struct State {
            #[serde(default)]
            enabled: Vec<String>,
        }
        serde_json::from_str::<State>(&raw)
            .map(|state| state.enabled.into_iter().collect())
            .unwrap_or_default()
    }

    fn write_state(&self) {
        let enabled: Vec<String> = self.enabled.read().unwrap().iter().cloned().collect();
        let body = json!({ "enabled": enabled });
        let _ = std::fs::create_dir_all(self.state_file.parent().unwrap_or(Path::new(".")));
        if let Err(err) = std::fs::write(
            &self.state_file,
            serde_json::to_vec_pretty(&body).unwrap_or_default(),
        ) {
            tracing::warn!("não consegui salvar o estado dos plugins: {err}");
        }
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<Vec<PluginInfo>, String> {
        {
            let installed = self.installed.read().unwrap();
            let Some(slot) = installed.get(id) else {
                return Err(trf!("plugin \"{id}\" was not found", "plugin \"{id}\" não encontrado"));
            };
            if enabled && slot.error.is_some() {
                return Err(trf!("plugin \"{id}\" is invalid and cannot be turned on", "plugin \"{id}\" está inválido e não pode ser ligado"));
            }
        }
        {
            let mut current = self.enabled.write().unwrap();
            if enabled {
                current.insert(id.to_string());
            } else {
                current.remove(id);
            }
        }
        self.write_state();
        Ok(self.list())
    }

    /// Apaga a pasta do plugin (e o storage dele). É uma ação explícita da
    /// interface; desligar ou sumir a pasta por fora continua não apagando nada.
    pub fn remove(&self, id: &str) -> Result<Vec<PluginInfo>, String> {
        let dir = {
            let installed = self.installed.read().unwrap();
            let Some(slot) = installed.get(id) else {
                return Err(trf!("plugin \"{id}\" is not installed", "plugin \"{id}\" não está instalado"));
            };
            slot.dir.clone()
        };
        // trava de segurança: só apaga pasta que está dentro da raiz de plugins
        if !dir.starts_with(&self.root) || dir == self.root {
            return Err(tr("the plugin folder is not inside the plugins folder", "a pasta do plugin não fica na pasta de plugins").to_string());
        }
        std::fs::remove_dir_all(&dir)
            .map_err(|err| trf!("could not delete the plugin folder: {err}", "não consegui apagar a pasta do plugin: {err}"))?;

        self.enabled.write().unwrap().remove(id);
        self.write_state();
        let _ = std::fs::remove_file(self.storage_path(id));
        if let Ok(mut logs) = self.logs.lock() {
            logs.retain(|line| line.plugin != id);
        }
        self.reload();
        Ok(self.list())
    }

    pub fn list(&self) -> Vec<PluginInfo> {
        let installed = self.installed.read().unwrap();
        let enabled = self.enabled.read().unwrap();
        let mut out: Vec<PluginInfo> = installed
            .iter()
            .map(|(id, slot)| {
                let manifest = slot.manifest.clone();
                PluginInfo {
                    id: id.clone(),
                    name: manifest
                        .as_ref()
                        .map(|m| m.name.clone())
                        .unwrap_or_else(|| id.clone()),
                    version: manifest.as_ref().map(|m| m.version.clone()).unwrap_or_default(),
                    description: manifest
                        .as_ref()
                        .map(|m| m.description.clone())
                        .unwrap_or_default(),
                    author: manifest.as_ref().map(|m| m.author.clone()).unwrap_or_default(),
                    enabled: enabled.contains(id),
                    permissions: slot.permissions.iter().map(|p| p.as_str().to_string()).collect(),
                    path: slot.dir.to_string_lossy().into_owned(),
                    error: slot.error.clone(),
                }
            })
            .collect();
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled.read().unwrap().contains(id)
    }

    fn require(&self, id: &str, permission: Option<Permission>) -> Result<Installed, String> {
        if !self.is_enabled(id) {
            return Err(trf!("plugin \"{id}\" is turned off", "plugin \"{id}\" está desligado"));
        }
        let installed = self.installed.read().unwrap();
        let slot = installed
            .get(id)
            .ok_or_else(|| trf!("plugin \"{id}\" was not found", "plugin \"{id}\" não encontrado"))?;
        if let Some(err) = &slot.error {
            return Err(trf!("plugin \"{id}\" is invalid: {err}", "plugin \"{id}\" inválido: {err}"));
        }
        if let Some(required) = permission {
            if !slot.permissions.contains(&required) {
                return Err(trf!(
                    "plugin \"{id}\" did not declare permission \"{}\" in plugin.json", "o plugin \"{id}\" não declarou a permissão \"{}\" no plugin.json",
                    required.as_str()
                ));
            }
        }
        Ok(slot.clone())
    }

    pub fn log(&self, plugin: &str, level: &str, message: &str) {
        let line = LogLine {
            at: now_ms(),
            plugin: plugin.to_string(),
            level: level.to_string(),
            message: message.chars().take(2000).collect(),
        };
        match level {
            "error" => tracing::error!(plugin, "{message}"),
            "warn" => tracing::warn!(plugin, "{message}"),
            _ => tracing::info!(plugin, "{message}"),
        }
        if let Ok(mut logs) = self.logs.lock() {
            logs.push_back(line);
            while logs.len() > LOG_LIMIT {
                logs.pop_front();
            }
        }
    }

    pub fn logs(&self) -> Vec<LogLine> {
        self.logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// HTML do plugin pronto para o iframe: entrada + assets relativos inline.
    pub fn bundle(&self, id: &str) -> Result<String, String> {
        let slot = self.require(id, None)?;
        let manifest = slot.manifest.clone().ok_or("manifesto ausente")?;
        let entry = safe_join(&slot.dir, &manifest.ui)?;
        let html = std::fs::read_to_string(&entry)
            .map_err(|err| trf!("could not read {}: {err}", "não consegui ler {}: {err}", entry.display()))?;
        let base = entry.parent().unwrap_or(&slot.dir).to_path_buf();
        Ok(inline_assets(&html, &base))
    }

    /// Resolve um ícone declarado pelo plugin para um data URI seguro.
    /// O caminho é relativo à pasta do plugin (ex.: "ui/icon.svg") e passa pelas
    /// mesmas travas de `safe_join`/`image_data_uri` usadas no bundle do painel.
    /// Isso permite que o pacote do plugin seja autocontido (sem depender de
    /// ícones embutidos no app).
    pub fn resolve_icon(&self, id: &str, icon: &str) -> Result<String, String> {
        let slot = self.require(id, None)?;
        image_data_uri(&slot.dir, icon).ok_or_else(|| {
            tr(
                "icon not found in the plugin package (use a relative path such as \"ui/icon.svg\")",
                "ícone não encontrado no pacote do plugin (use um caminho relativo como \"ui/icon.svg\")",
            )
            .to_string()
        })
    }

    fn storage_path(&self, id: &str) -> PathBuf {
        self.data_dir.join(format!("{id}.json"))
    }

    fn storage_read(&self, id: &str) -> serde_json::Map<String, Value> {
        let raw = std::fs::read_to_string(self.storage_path(id)).unwrap_or_default();
        serde_json::from_str::<serde_json::Map<String, Value>>(&raw).unwrap_or_default()
    }

    // ---- API exposta aos plugins ----

    pub async fn call(&self, app: &AppHandle, id: &str, method: &str, args: Value) -> Result<Value, String> {
        match method {
            "log" => {
                self.require(id, None)?;
                let level = args.get("level").and_then(Value::as_str).unwrap_or("info");
                let message = args.get("message").and_then(Value::as_str).unwrap_or("");
                self.log(id, level, message);
                Ok(Value::Null)
            }
            "app.info" => {
                self.require(id, None)?;
                let state = app.state::<AppState>();
                let engine_ready = state.engine().await.is_some();
                Ok(json!({
                    "version": app.package_info().version.to_string(),
                    "engineReady": engine_ready,
                    "pluginId": id,
                }))
            }
            "torrents.list" => {
                self.require(id, Some(Permission::TorrentsRead))?;
                let snapshot = app.state::<AppState>().snapshot().await;
                serde_json::to_value(snapshot.torrents).map_err(|err| format!("{err}"))
            }
            "torrents.get" => {
                self.require(id, Some(Permission::TorrentsRead))?;
                let hash = arg_str(&args, "infoHash")?;
                let state = app.state::<AppState>();
                let snapshot = state.snapshot().await;
                match snapshot.torrents.into_iter().find(|t| t.info_hash == hash) {
                    Some(torrent) => {
                        let mut value =
                            serde_json::to_value(&torrent).map_err(|err| format!("{err}"))?;
                        // A API de plugins sempre devolveu os detalhes junto;
                        // eles saíram do snapshot, então buscamos sob demanda.
                        if let Some(engine) = state.engine().await {
                            if let Ok(details) = engine.details(&hash).await {
                                if let (Some(target), Ok(serde_json::Value::Object(extra))) =
                                    (value.as_object_mut(), serde_json::to_value(&details))
                                {
                                    target.extend(extra);
                                }
                            }
                        }
                        Ok(value)
                    }
                    None => Err(trf!("torrent {hash} is not in the list", "torrent {hash} não está na lista")),
                }
            }
            "torrents.pause" | "torrents.resume" => {
                self.require(id, Some(Permission::TorrentsControl))?;
                let hash = arg_str(&args, "infoHash")?;
                let state = app.state::<AppState>();
                let engine = state
                    .engine()
                    .await
                    .ok_or_else(|| tr("the engine is not ready yet", "o motor ainda não está pronto").to_string())?;
                let result = if method == "torrents.pause" {
                    engine.pause(&hash).await
                } else {
                    engine.resume(&hash).await
                };
                result.map_err(|err| format!("{err:#}"))?;
                emit_snapshot(app).await;
                Ok(Value::Null)
            }
            "torrents.remove" => {
                self.require(id, Some(Permission::TorrentsControl))?;
                let hash = arg_str(&args, "infoHash")?;
                let delete_files = args
                    .get("deleteFiles")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let state = app.state::<AppState>();
                let engine = state
                    .engine()
                    .await
                    .ok_or_else(|| tr("the engine is not ready yet", "o motor ainda não está pronto").to_string())?;
                engine
                    .remove(&hash, delete_files)
                    .await
                    .map_err(|err| format!("{err:#}"))?;
                emit_snapshot(app).await;
                Ok(Value::Null)
            }
            "torrents.add" => {
                self.require(id, Some(Permission::TorrentsAdd))?;
                let source = arg_str(&args, "source")?;
                let state = app.state::<AppState>();
                let engine = state
                    .engine()
                    .await
                    .ok_or_else(|| tr("the engine is not ready yet", "o motor ainda não está pronto").to_string())?;
                let lower = source.to_ascii_lowercase();
                let view = if lower.starts_with("magnet:") {
                    engine.add_magnet(&source).await
                } else {
                    engine.add_torrent_file(&source).await
                };
                let view = view.map_err(|err| format!("{err:#}"))?;
                emit_snapshot(app).await;
                serde_json::to_value(view).map_err(|err| format!("{err}"))
            }
            "storage.get" => {
                self.require(id, Some(Permission::Storage))?;
                let key = arg_str(&args, "key")?;
                Ok(self.storage_read(id).get(&key).cloned().unwrap_or(Value::Null))
            }
            "storage.set" => {
                self.require(id, Some(Permission::Storage))?;
                let key = arg_str(&args, "key")?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                let encoded = serde_json::to_string(&value).unwrap_or_default();
                if encoded.len() > STORAGE_VALUE_LIMIT {
                    return Err(tr(
                        "value is too large for plugin storage",
                        "valor grande demais para o armazenamento do plugin",
                    )
                    .to_string());
                }
                let mut map = self.storage_read(id);
                map.insert(key, value);
                let path = self.storage_path(id);
                let _ = std::fs::create_dir_all(&self.data_dir);
                std::fs::write(&path, serde_json::to_vec_pretty(&map).unwrap_or_default())
                    .map_err(|err| trf!("could not save the plugin data: {err}", "não consegui salvar os dados do plugin: {err}"))?;
                Ok(Value::Null)
            }
            "storage.delete" => {
                self.require(id, Some(Permission::Storage))?;
                let key = arg_str(&args, "key")?;
                let mut map = self.storage_read(id);
                map.remove(&key);
                let _ = std::fs::write(
                    self.storage_path(id),
                    serde_json::to_vec_pretty(&map).unwrap_or_default(),
                );
                Ok(Value::Null)
            }
            "storage.list" => {
                self.require(id, Some(Permission::Storage))?;
                let keys: Vec<String> = self.storage_read(id).keys().cloned().collect();
                Ok(json!(keys))
            }
            "notify" => {
                self.require(id, Some(Permission::Notifications))?;
                let title = arg_str(&args, "title")?;
                let body = args.get("body").and_then(Value::as_str).unwrap_or("").to_string();
                let _ = tauri::Emitter::emit(
                    app,
                    "plugins:notify",
                    json!({ "plugin": id, "title": title, "body": body }),
                );
                Ok(Value::Null)
            }
            // IP Guardian: o plugin lê e configura o mecanismo nativo — nunca o
            // substitui. Tudo exige a permissão network:guard no manifesto.
            "guardian.get" | "guardian.status" | "guardian.interfaces" => {
                self.require(id, Some(Permission::NetworkGuard))?;
                let value = match method {
                    "guardian.get" => serde_json::to_value(crate::guardian::config()),
                    "guardian.status" => serde_json::to_value(crate::guardian::status()),
                    _ => serde_json::to_value(crate::guardian::interfaces()),
                };
                value.map_err(|err| format!("{err}"))
            }
            "guardian.set" => {
                self.require(id, Some(Permission::NetworkGuard))?;
                let incoming: crate::guardian::GuardianConfig = serde_json::from_value(
                    args.get("config").cloned().unwrap_or(Value::Null),
                )
                .map_err(|err| trf!("invalid configuration: {err}", "configuração inválida: {err}"))?;
                let previous = crate::guardian::config();
                let next = crate::guardian::set_from_plugin(id, incoming);
                // Só vale reiniciar o motor quando o bind realmente muda: trocar
                // de interface com a guarda desligada não reposiciona socket nenhum.
                if next.enabled != previous.enabled
                    || (next.enabled && next.device != previous.device)
                {
                    let _ = app.state::<AppState>().restart_engine(app).await;
                }
                serde_json::to_value(next).map_err(|err| format!("{err}"))
            }
            other => Err(trf!("unknown method: {other}", "método desconhecido: {other}")),
        }
    }
}

fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(|v| v.to_string())
        .ok_or_else(|| format!("argumento \"{key}\" ausente"))
}

fn read_manifest(path: &Path) -> Result<(Manifest, BTreeSet<Permission>), String> {
    let raw = std::fs::read_to_string(path).map_err(|err| trf!("could not read: {err}", "não consegui ler: {err}"))?;
    let manifest: Manifest =
        serde_json::from_str(&raw).map_err(|err| trf!("plugin.json is invalid: {err}", "plugin.json inválido: {err}"))?;
    validate_id(&manifest.id)?;
    if manifest.name.trim().is_empty() {
        return Err(tr("the \"name\" field cannot be empty", "o campo \"name\" não pode ficar vazio").to_string());
    }
    let mut permissions = BTreeSet::new();
    for text in &manifest.permissions {
        match Permission::parse(text) {
            Some(permission) => {
                permissions.insert(permission);
            }
            None => {
                let valid: Vec<&str> = Permission::ALL.iter().map(|p| p.as_str()).collect();
                return Err(trf!(
                    "unknown permission \"{text}\" (valid: {})", "permissão desconhecida \"{text}\" (válidas: {})",
                    valid.join(", ")
                ));
            }
        }
    }
    Ok((manifest, permissions))
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 {
        return Err("o \"id\" precisa ter entre 1 e 64 caracteres".to_string());
    }
    let valid = id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
    if !valid {
        return Err(trf!(
            "\"id\" \"{id}\" only accepts lowercase letters, numbers, dot, hyphen and underscore", "o \"id\" \"{id}\" só aceita minúsculas, números, ponto, hífen e sublinhado"
        ));
    }
    Ok(())
}

/// Junta um caminho relativo à pasta do plugin sem deixar escapar dela.
fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.trim().is_empty() {
        return Err("caminho vazio no manifesto".to_string());
    }
    let candidate = Path::new(relative);
    if candidate.is_absolute()
        || candidate
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(trf!(
            "path is outside the plugin folder: {relative}",
            "caminho fora da pasta do plugin: {relative}",
        ));
    }
    Ok(base.join(candidate))
}

/// Substitui `<script src="x.js">` e `<link rel="stylesheet" href="x.css">`
/// por conteúdo inline: o plugin roda em iframe isolado, sem rede.
fn inline_assets(html: &str, base: &Path) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find('>') else {
            out.push_str(tail);
            return out;
        };
        let tag = &tail[..=end];
        let lower = tag.to_ascii_lowercase();
        let is_script = lower.starts_with("<script");
        let is_style = lower.starts_with("<link") && lower.contains("stylesheet");
        let is_image = lower.starts_with("<img");
        if is_image {
            // imagem do plugin vira data URI: o iframe é origem opaca, sem rede
            if let Some((from, to, path)) = attr_span(tag, "src") {
                if let Some(uri) = image_data_uri(base, &path) {
                    out.push_str(&tag[..from]);
                    out.push_str(&uri);
                    out.push_str(&tag[to..]);
                    rest = &tail[end + 1..];
                    continue;
                }
            }
        }
        let replaced = if is_script || is_style {
            let attribute = if is_script { "src" } else { "href" };
            extract_attr(tag, attribute).and_then(|path| {
                if path.starts_with("http://")
                    || path.starts_with("https://")
                    || path.starts_with("data:")
                    || path.starts_with("//")
                {
                    return None;
                }
                let file = safe_join(base, &path).ok()?;
                let content = std::fs::read_to_string(file).ok()?;
                Some(if is_script {
                    format!("<script>\n{content}\n</script>")
                } else {
                    format!("<style>\n{content}\n</style>")
                })
            })
        } else {
            None
        };
        match replaced {
            Some(replacement) => out.push_str(&replacement),
            None => out.push_str(tag),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Lê `attr="x"`, `attr='x'` ou `attr=x` — plugins escrevem HTML de todo jeito.
fn extract_attr(tag: &str, attribute: &str) -> Option<String> {
    attr_span(tag, attribute).map(|(_, _, value)| value)
}

/// Como [`extract_attr`], mas devolve também onde o valor começa e termina
/// dentro da tag (para trocar só ele e preservar os outros atributos).
fn attr_span(tag: &str, attribute: &str) -> Option<(usize, usize, String)> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(offset) = lower[from..].find(attribute) {
        let start = from + offset;
        // precisa ser o atributo inteiro (`src`, não `data-src`), seguido de `=`
        let boundary_ok = start == 0
            || !tag[..start]
                .chars()
                .next_back()
                .map(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                .unwrap_or(false);
        let after = &tag[start + attribute.len()..];
        if boundary_ok && lower[start + attribute.len()..].trim_start().starts_with('=') {
            let eq = start + attribute.len() + (after.len() - after.trim_start().len());
            let raw = &tag[eq + 1..];
            let value_at = eq + 1 + (raw.len() - raw.trim_start().len());
            let value = &tag[value_at..];
            let first = value.chars().next()?;
            if first == '"' || first == '\'' {
                let rest = &value[first.len_utf8()..];
                let end = rest.find(first)?;
                return Some((value_at + 1, value_at + 1 + end, rest[..end].to_string()));
            }
            let end = value
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(value.len());
            if end == 0 {
                return None;
            }
            return Some((value_at, value_at + end, value[..end].to_string()));
        }
        from = start + attribute.len();
    }
    None
}


/// Lê a imagem do plugin e devolve `data:<mime>;base64,...` (ou `None`).
fn image_data_uri(base: &Path, path: &str) -> Option<String> {
    if path.starts_with("http://")
        || path.starts_with("https://")
        || path.starts_with("data:")
        || path.starts_with("//")
    {
        return None;
    }
    let file = safe_join(base, path).ok()?;
    let bytes = std::fs::read(&file).ok()?;
    if bytes.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mime = match file
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        _ => return None,
    };
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aceita_manifesto_valido() {
        let dir = std::env::temp_dir().join(format!("st-plugin-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugin.json");
        std::fs::write(
            &path,
            r#"{ "id": "exemplo", "name": "Exemplo", "permissions": ["torrents:read", "storage"] }"#,
        )
        .unwrap();
        let (manifest, permissions) = read_manifest(&path).unwrap();
        assert_eq!(manifest.id, "exemplo");
        assert_eq!(manifest.ui, "ui/index.html", "entrada padrão");
        assert!(permissions.contains(&Permission::TorrentsRead));
        assert!(permissions.contains(&Permission::Storage));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recusa_permissao_desconhecida() {
        let dir = std::env::temp_dir().join(format!("st-plugin-bad-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugin.json");
        std::fs::write(
            &path,
            r#"{ "id": "exemplo", "name": "Exemplo", "permissions": ["root"] }"#,
        )
        .unwrap();
        let err = read_manifest(&path).unwrap_err();
        assert!(err.contains(tr("unknown permission", "permissão desconhecida")), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recusa_id_com_caracteres_estranhos() {
        assert!(validate_id("quantum-share").is_ok());
        assert!(validate_id("../escape").is_err());
        assert!(validate_id("").is_err());
    }

    #[test]
    fn assets_relativos_entram_inline_e_rede_fica_de_fora() {
        let dir = std::env::temp_dir().join(format!("st-plugin-html-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ui.js"), "console.log('oi');").unwrap();
        std::fs::write(dir.join("ui.css"), "body{color:red}").unwrap();
        let html = r#"<link rel="stylesheet" href="ui.css"><script src="ui.js"></script><script src="https://cdn.example/x.js"></script><img src="foto.png">"#;
        let out = inline_assets(html, &dir);
        assert!(out.contains("body{color:red}"), "{out}");
        assert!(out.contains("console.log('oi')"), "{out}");
        assert!(out.contains("https://cdn.example/x.js"), "rede não é inline: {out}");
        assert!(out.contains("<img src=\"foto.png\">"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }



    #[test]
    fn plugin_de_exemplo_sai_do_bundle_sem_assets_externos() {
        // o plugin real de exemplo (plugins/ é cópia local, fora do git): se
        // ele sair com <link>/<script src>, o iframe abre vazio (sem CSS nem
        // JS) — foi o bug do painel em branco. Sem a pasta, o teste não vale.
        let Some(base) = ["relatorio", "report"]
            .iter()
            .map(|name| Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins").join(name).join("ui"))
            .find(|path| path.join("index.html").exists())
        else {
            eprintln!("plugin de exemplo não está em plugins/; teste ignorado");
            return;
        };
        let html = std::fs::read_to_string(base.join("index.html")).unwrap();
        let out = inline_assets(&html, &base);
        assert!(!out.contains("href='style.css'"), "{out}");
        assert!(!out.contains("src='main.js'"), "{out}");
        assert!(out.contains(".m-label"), "css do plugin não entrou");
        assert!(out.contains("sweet.torrents.list"), "js do plugin não entrou");
    }

    #[test]
    fn aceita_atributos_com_aspas_simples_e_sem_aspas() {
        let dir = std::env::temp_dir().join(format!("st-plugin-quotes-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.css"), "h1{color:blue}").unwrap();
        std::fs::write(dir.join("b.js"), "var x = 1;").unwrap();
        std::fs::write(dir.join("c.css"), "h2{color:green}").unwrap();
        let html = "<link rel='stylesheet' href='a.css'><script src='b.js'></script><link rel=stylesheet href=c.css>";
        let out = inline_assets(html, &dir);
        assert!(out.contains("h1{color:blue}"), "{out}");
        assert!(out.contains("var x = 1;"), "{out}");
        assert!(out.contains("h2{color:green}"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }


    #[test]
    fn imagem_relativa_vira_data_uri_e_rede_fica_de_fora() {
        use base64::Engine as _;
        let dir = std::env::temp_dir().join(format!("st-plugin-img-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
            .unwrap();
        std::fs::write(dir.join("logo.png"), png).unwrap();
        let html = "<img class='logo' src='logo.png'><img src='https://exemplo/x.png'>";
        let out = inline_assets(html, &dir);
        assert!(out.contains("data:image/png;base64,"), "{out}");
        assert!(!out.contains("logo.png"), "{out}");
        assert!(out.contains("class='logo'"), "atributos preservados: {out}");
        assert!(out.contains("https://exemplo/x.png"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_src_nao_e_confundido_com_src() {
        let dir = std::env::temp_dir();
        let html = "<script data-src='x.js'>ok()</script>";
        assert_eq!(inline_assets(html, &dir), html);
    }
    #[test]
    fn caminho_para_fora_da_pasta_e_recusado() {
        let base = std::env::temp_dir();
        assert!(safe_join(&base, "ui/index.html").is_ok());
        assert!(safe_join(&base, "../segredo").is_err());
        assert!(safe_join(&base, "C:/Windows/system32").is_err());
    }

    fn manager_de_teste(name: &str) -> (Plugins, PathBuf) {
        let base = std::env::temp_dir().join(format!("st-plugins-{name}-{}", now_ms()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("plugins");
        std::fs::create_dir_all(&root).unwrap();
        let manager = Plugins {
            root,
            data_dir: base.join("plugin-data"),
            state_file: base.join("plugins-state.json"),
            installed: std::sync::RwLock::new(BTreeMap::new()),
            enabled: std::sync::RwLock::new(BTreeSet::new()),
            logs: std::sync::Mutex::new(VecDeque::new()),
        };
        manager.reload();
        (manager, base)
    }

    fn escreve_plugin(root: &Path, id: &str, version: &str) {
        let dir = root.join(id);
        std::fs::create_dir_all(dir.join("ui")).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            format!(
                r#"{{ "id": "{id}", "name": "Teste", "version": "{version}", "ui": "ui/index.html" }}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("ui/index.html"), "<!doctype html><title>oi</title>").unwrap();
    }

    #[test]
    fn remover_plugin_apaga_pasta_estado_e_storage() {
        let (manager, base) = manager_de_teste("remove");
        escreve_plugin(&manager.root, "exemplo", "0.1.0");
        manager.reload();
        manager.set_enabled("exemplo", true).unwrap();
        std::fs::create_dir_all(&manager.data_dir).unwrap();
        std::fs::write(manager.storage_path("exemplo"), "{}").unwrap();
        assert!(manager.list().iter().any(|p| p.id == "exemplo" && p.enabled));

        let after = manager.remove("exemplo").unwrap();
        assert!(after.is_empty(), "lista local recarregada sem o plugin");
        assert!(!manager.root.join("exemplo").exists(), "pasta apagada");
        assert!(!manager.storage_path("exemplo").exists(), "storage apagado");
        assert!(
            !std::fs::read_to_string(&manager.state_file)
                .unwrap_or_default()
                .contains("exemplo"),
            "estado salvo não pode manter o id"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remover_recusa_plugin_fora_da_raiz() {
        let (manager, base) = manager_de_teste("remove-fora");
        let outside = base.join("fora");
        std::fs::create_dir_all(&outside).unwrap();
        manager.installed.write().unwrap().insert(
            "invasor".to_string(),
            Installed {
                dir: outside.clone(),
                manifest: None,
                permissions: BTreeSet::new(),
                error: Some("fora da raiz".to_string()),
            },
        );

        assert!(manager.remove("invasor").is_err());
        assert!(outside.exists(), "nada fora da raiz pode ser apagado");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn limpa_temporarios_de_instalacao_sem_tocar_nos_plugins() {
        let (manager, base) = manager_de_teste("limpa");
        escreve_plugin(&manager.root, "exemplo", "0.1.0");
        std::fs::create_dir_all(manager.root.join(".staging-exemplo-1")).unwrap();
        std::fs::create_dir_all(manager.root.join(".old-exemplo-1")).unwrap();

        cleanup_temp_dirs(&manager.root);

        assert!(!manager.root.join(".staging-exemplo-1").exists());
        assert!(!manager.root.join(".old-exemplo-1").exists());
        assert!(manager.root.join("exemplo/plugin.json").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }
}