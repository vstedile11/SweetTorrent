//! Comandos de plugin expostos à interface.

use serde_json::Value;
use tauri::{AppHandle, State};

use super::store::{self, StorePlugin};
use super::{PluginInfo, Plugins};

#[tauri::command]
pub fn plugins_list(plugins: State<'_, Plugins>) -> Vec<PluginInfo> {
    plugins.list()
}

#[tauri::command]
pub fn plugins_set_enabled(
    app: AppHandle,
    plugins: State<'_, Plugins>,
    id: String,
    enabled: bool,
) -> Result<Vec<PluginInfo>, String> {
    let list = plugins.set_enabled(&id, enabled)?;
    if !enabled {
        // plugin que morreu não pode deixar uma guarda órfã pendurada
        tauri::async_runtime::spawn(async move {
            crate::guardian::release_if_owned_by(&app, &id).await;
        });
    }
    Ok(list)
}

#[tauri::command]
pub fn plugins_reload(plugins: State<'_, Plugins>) -> Vec<PluginInfo> {
    plugins.reload();
    plugins.list()
}

/// Exclui a pasta de um plugin instalado. Se ele tinha ativado o IP Guardian,
/// a guarda é liberada — senão sobraria uma trava sem interface para desligar.
#[tauri::command]
pub fn plugins_remove(
    app: AppHandle,
    plugins: State<'_, Plugins>,
    id: String,
) -> Result<Vec<PluginInfo>, String> {
    let list = plugins.remove(&id)?;
    tauri::async_runtime::spawn(async move {
        crate::guardian::release_if_owned_by(&app, &id).await;
    });
    Ok(list)
}

#[tauri::command]
pub fn plugins_root(plugins: State<'_, Plugins>) -> String {
    plugins.root().to_string_lossy().into_owned()
}

/// Abre a pasta de plugins no explorador do sistema.
#[tauri::command]
pub fn plugins_open_dir(plugins: State<'_, Plugins>) -> Result<(), String> {
    let dir = plugins.root().to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|err| trf!("could not create the folder: {err}", "não consegui criar a pasta: {err}"))?;
    tauri_plugin_opener::open_path(dir.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|err| trf!("could not open the folder: {err}", "não consegui abrir a pasta: {err}"))
}

/// HTML do plugin já pronto (assets relativos inlinados) para o iframe.
#[tauri::command]
pub fn plugin_bundle(plugins: State<'_, Plugins>, id: String) -> Result<String, String> {
    plugins.bundle(&id)
}

/// Resolve um ícone de UI do plugin para um data URI seguro (asset do pacote).
#[tauri::command]
pub fn plugin_resolve_icon(
    plugins: State<'_, Plugins>,
    id: String,
    icon: String,
) -> Result<String, String> {
    plugins.resolve_icon(&id, &icon)
}

/// Catálogo da loja (GitHub) cruzado com o que já está instalado.
#[tauri::command]
pub async fn plugin_store_list(
    plugins: State<'_, Plugins>,
    force: Option<bool>,
) -> Result<Vec<StorePlugin>, String> {
    store::list(&plugins, force.unwrap_or(false)).await
}

/// Baixa e instala/atualiza um plugin da loja; devolve a lista local.
#[tauri::command]
pub async fn plugin_store_install(
    plugins: State<'_, Plugins>,
    id: String,
) -> Result<Vec<PluginInfo>, String> {
    store::install(&plugins, &id).await
}

/// Única porta de entrada da API de plugins: o id vem do chamador que o host
/// montou (iframe registrado), nunca de um argumento controlado pelo plugin.
#[tauri::command]
pub async fn plugin_call(
    app: AppHandle,
    plugins: State<'_, Plugins>,
    plugin_id: String,
    method: String,
    args: Option<Value>,
) -> Result<Value, String> {
    plugins
        .call(&app, &plugin_id, &method, args.unwrap_or(Value::Null))
        .await
}

#[tauri::command]
pub fn plugins_logs(plugins: State<'_, Plugins>) -> Vec<super::LogLine> {
    plugins.logs()
}
