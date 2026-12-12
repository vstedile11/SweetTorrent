//! Loja de plugins.
//!
//! O catálogo é um `index.json` estático no repositório
//! `vstedile11/SweetTorrent-plugins`; cada plugin lista os arquivos que precisa.
//! O app baixa só o plugin escolhido, monta tudo numa pasta temporária, valida
//! o manifesto e só então troca a versão antiga — se algo falhar no meio, a
//! instalação anterior continua intacta.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::{PluginInfo, Plugins};

use crate::locale::tr;

const OWNER: &str = "vstedile11";
const REPO: &str = "SweetTorrent-plugins";
const BRANCH: &str = "main";
const INDEX_URL: &str =
    "https://raw.githubusercontent.com/vstedile11/SweetTorrent-plugins/main/index.json";
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);

const MAX_FILES: usize = 64;
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
struct Index {
    #[serde(default = "default_schema")]
    schema: u32,
    #[serde(default)]
    plugins: Vec<Entry>,
}

fn default_schema() -> u32 {
    1
}

#[derive(Debug, Clone, Deserialize)]
struct Entry {
    id: String,
    #[serde(default)]
    name: String,
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    dir: String,
    #[serde(default)]
    files: Vec<String>,
}

/// O que a página de plugins mostra na prateleira da loja.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorePlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub permissions: Vec<String>,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub enabled: bool,
    pub update_available: bool,
}

/// Catálogo em memória; evita bater no GitHub a cada abertura da página.
static INDEX: Mutex<Option<(Instant, Index)>> = Mutex::new(None);
/// Uma instalação por vez: duas cópias baixando para a mesma pasta se atropelam.
static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn index_url() -> String {
    // escape só para desenvolvimento: aponta o catálogo para um arquivo local
    // servido por HTTP, sem recompilar o app.
    if let Ok(url) = std::env::var("SWEETTORRENT_PLUGIN_INDEX") {
        if !url.trim().is_empty() {
            return url.trim().to_string();
        }
    }
    INDEX_URL.to_string()
}

fn raw_base() -> String {
    if let Ok(base) = std::env::var("SWEETTORRENT_PLUGIN_RAW") {
        if !base.trim().is_empty() {
            return format!("{}/", base.trim().trim_end_matches('/'));
        }
    }
    format!("https://raw.githubusercontent.com/{OWNER}/{REPO}/{BRANCH}/")
}

fn client() -> Result<&'static reqwest::Client, String> {
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let built = reqwest::Client::builder()
        .user_agent(format!("SweetTorrent/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|err| trf!("could not create the HTTP client: {err}", "não consegui criar o cliente HTTP: {err}"))?;
    Ok(CLIENT.get_or_init(|| built))
}

async fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    let response = client()?
        .get(url)
        .send()
        .await
        .map_err(|err| format!("falha de rede: {err}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("o servidor respondeu {status}"));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|err| format!("resposta interrompida: {err}"))?;
    Ok(bytes.to_vec())
}

async fn fetch_index() -> Result<Index, String> {
    let url = index_url();
    let bytes = get_bytes(&url).await.map_err(|err| {
        trf!("could not load the plugin store ({err}) — check your connection", "não consegui carregar a loja de plugins ({err}) — verifique a conexão")
    })?;
    let index: Index = serde_json::from_slice(&bytes)
        .map_err(|err| trf!("the store catalog has an invalid format: {err}", "o catálogo da loja está em formato inválido: {err}"))?;
    if index.schema != 1 {
        return Err(trf!(
            "the store catalog uses format {}, but this app understands format 1", "o catálogo da loja usa o formato {}, mas este app entende o 1",
            index.schema
        ));
    }
    Ok(index)
}

async fn index(force: bool) -> Result<Index, String> {
    if !force {
        let cached = INDEX.lock();
        if let Some((at, index)) = cached.as_ref() {
            if at.elapsed() < CACHE_TTL {
                return Ok(index.clone());
            }
        }
    }
    let fetched = fetch_index().await?;
    *INDEX.lock() = Some((Instant::now(), fetched.clone()));
    Ok(fetched)
}

/// Se o catálogo traz uma versão mais nova que a instalada.
fn remote_is_newer(remote: &str, local: Option<&str>) -> bool {
    let Some(local) = local.map(str::trim).filter(|text| !text.is_empty()) else {
        return true;
    };
    let remote = remote.trim();
    match (
        semver::Version::parse(remote),
        semver::Version::parse(local),
    ) {
        (Ok(remote), Ok(local)) => remote > local,
        // Versão fora do padrão: qualquer diferença conta como atualização.
        _ => remote != local,
    }
}

/// Ids da loja viram nome de pasta: nada de ponto, barra ou acento.
fn validate_store_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 {
        return Err(tr("the catalog has a plugin with an empty or too long id", "o catálogo tem um plugin com id vazio ou longo demais").to_string());
    }
    let valid = id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'));
    if !valid {
        return Err(trf!(
            "the catalog has an invalid id (\"{id}\"); use lowercase letters, numbers, hyphen and underscore", "o catálogo tem um id inválido (\"{id}\"); use minúsculas, números, hífen e sublinhado"
        ));
    }
    Ok(())
}

/// Caminho relativo de arquivo dentro do plugin, sem escapar da pasta.
fn validate_rel_path(raw: &str) -> Result<PathBuf, String> {
    let text = raw.trim();
    if text.is_empty() || text.len() > 200 {
        return Err(tr("the catalog has an empty or too long file path", "o catálogo tem um caminho de arquivo vazio ou longo demais").to_string());
    }
    if text.starts_with('/') || text.contains('\\') || text.contains(':') {
        return Err(trf!("the catalog has an invalid path: {text}", "o catálogo tem um caminho inválido: {text}"));
    }
    let mut path = PathBuf::new();
    for part in Path::new(text).components() {
        match part {
            Component::Normal(part) => path.push(part),
            _ => return Err(trf!("the catalog has an invalid path: {text}", "o catálogo tem um caminho inválido: {text}")),
        }
    }
    if path.as_os_str().is_empty() {
        return Err(trf!("the catalog has an invalid path: {text}", "o catálogo tem um caminho inválido: {text}"));
    }
    Ok(path)
}

fn validate_entry(entry: &Entry) -> Result<(), String> {
    validate_store_id(&entry.id)?;
    if entry.version.trim().is_empty() {
        return Err(trf!("\"{}\" has no version in the catalog", "\"{}\" está sem versão no catálogo", entry.id));
    }
    if entry.files.is_empty() {
        return Err(trf!("\"{}\" lists no files in the catalog", "\"{}\" não lista arquivos no catálogo", entry.id));
    }
    if entry.files.len() > MAX_FILES {
        return Err(trf!("\"{}\" has too many files in the catalog", "\"{}\" tem arquivos demais no catálogo", entry.id));
    }
    let expected = format!("plugins/{}", entry.id);
    if entry.dir != expected {
        return Err(trf!(
            "\"{}\" points to folder \"{}\"; expected \"{expected}\"", "\"{}\" aponta para a pasta \"{}\"; o esperado é \"{expected}\"",
            entry.id, entry.dir
        ));
    }
    for file in &entry.files {
        validate_rel_path(file)?;
    }
    Ok(())
}

/// Lista o catálogo já cruzado com o que está instalado localmente.
pub async fn list(plugins: &Plugins, force: bool) -> Result<Vec<StorePlugin>, String> {
    let index = index(force).await?;
    let local: BTreeMap<String, PluginInfo> = plugins
        .list()
        .into_iter()
        .map(|plugin| (plugin.id.clone(), plugin))
        .collect();

    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for entry in index.plugins {
        // catálogo com id repetido ou inseguro não derruba a lista inteira
        if validate_entry(&entry).is_err() || !seen.insert(entry.id.clone()) {
            continue;
        }
        let found = local.get(&entry.id);
        let installed = found.is_some();
        let installed_version = found
            .and_then(|plugin| (!plugin.version.trim().is_empty()).then(|| plugin.version.clone()));
        out.push(StorePlugin {
            id: entry.id.clone(),
            name: if entry.name.trim().is_empty() {
                entry.id.clone()
            } else {
                entry.name
            },
            version: entry.version.clone(),
            description: entry.description,
            author: entry.author,
            permissions: entry.permissions,
            installed,
            installed_version: installed_version.clone(),
            enabled: found.map(|plugin| plugin.enabled).unwrap_or(false),
            update_available: installed
                && remote_is_newer(&entry.version, installed_version.as_deref()),
        });
    }
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

/// Instala/atualiza um plugin da loja e devolve a lista local recarregada.
pub async fn install(plugins: &Plugins, id: &str) -> Result<Vec<PluginInfo>, String> {
    let _guard = INSTALL.lock().await;
    let index = index(false).await?;
    let entry = index
        .plugins
        .into_iter()
        .find(|entry| entry.id == id)
        .ok_or_else(|| trf!("plugin \"{id}\" is not in the store", "o plugin \"{id}\" não está na loja"))?;
    validate_entry(&entry)?;
    install_into(plugins.root(), &entry).await?;
    plugins.reload();
    Ok(plugins.list())
}

async fn install_into(root: &Path, entry: &Entry) -> Result<(), String> {
    let target = root.join(&entry.id);
    let stamp = now_ms();
    let staging = root.join(format!(".staging-{}-{stamp}", entry.id));

    remove_with_retry(&staging).await;
    std::fs::create_dir_all(&staging)
        .map_err(|err| trf!("could not create the temporary folder: {err}", "não consegui criar a pasta temporária: {err}"))?;

    if let Err(err) = download_files(&staging, entry).await {
        remove_with_retry(&staging).await;
        return Err(err);
    }

    // No Windows, o rename de uma pasta recém-escrita pode ser negado porque o
    // antivírus/indexador ainda está com ela aberta. Tenta de novo algumas
    // vezes e, se continuar, copia arquivo a arquivo para o destino.
    let had_old = target.exists();
    let backup = root.join(format!(".old-{}-{stamp}", entry.id));
    if had_old {
        rename_with_retry(&target, &backup)
            .await
            .map_err(|err| trf!("could not replace the installed version: {err}", "não consegui substituir a versão instalada: {err}"))?;
    }

    let activated = match rename_with_retry(&staging, &target).await {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            // destino parcial de uma tentativa anterior não pode se misturar
            // com os arquivos novos
            remove_with_retry(&target).await;
            match copy_tree_with_retry(&staging, &target).await {
                Ok(()) => {
                    remove_with_retry(&staging).await;
                    Ok(())
                }
                Err(copy_err) => {
                    remove_with_retry(&target).await;
                    Err(trf!(
                        "could not activate the new version: {rename_err}; copying it directly failed too: {copy_err}", "não consegui ativar a nova versão: {rename_err}; a cópia direta também falhou: {copy_err}"
                    ))
                }
            }
        }
    };

    match activated {
        Ok(()) => {
            if had_old {
                remove_with_retry(&backup).await;
            }
            Ok(())
        }
        Err(err) => {
            if had_old {
                if rename_with_retry(&backup, &target).await.is_err()
                    && copy_tree_with_retry(&backup, &target).await.is_ok()
                {
                    remove_with_retry(&backup).await;
                }
            }
            remove_with_retry(&staging).await;
            Err(err)
        }
    }
}

/// Windows: antivírus/indexador pode segurar a pasta por alguns instantes.
async fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut delay = 40u64;
    let mut last: Option<std::io::Error> = None;
    for attempt in 0..8 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last = Some(err);
                if attempt < 7 {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    delay = (delay * 2).min(500);
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("rename falhou sem erro")))
}

async fn copy_tree_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last: Option<std::io::Error> = None;
    for attempt in 0..3 {
        match copy_tree(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last = Some(err);
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let _ = std::fs::remove_dir_all(to);
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other(tr("the copy failed without an error", "cópia falhou sem erro"))))
}

async fn remove_with_retry(path: &Path) {
    for attempt in 0..5 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => {
                if attempt < 4 {
                    tokio::time::sleep(Duration::from_millis(40 * (attempt + 1))).await;
                }
            }
        }
    }
}

/// Cópia recursiva: fallback quando o Windows recusa o rename da pasta.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if source.is_dir() {
            copy_tree(&source, &destination)?;
        } else {
            std::fs::copy(&source, &destination)?;
        }
    }
    Ok(())
}

/// Baixa todos os arquivos do catálogo e confere o manifesto antes da troca.
async fn download_files(staging: &Path, entry: &Entry) -> Result<(), String> {
    let base = raw_base();
    let mut total = 0usize;

    for file in &entry.files {
        let relative = validate_rel_path(file)?;
        let url = format!(
            "{}{}/{}",
            base,
            entry.dir,
            relative.to_string_lossy().replace('\\', "/")
        );
        // a URL vai na mensagem: quando o arquivo não existe no repositório,
        // o 404 precisa dizer qual caminho o catálogo pediu
        let bytes = get_bytes(&url)
            .await
            .map_err(|err| format!("baixando \"{file}\" de {url}: {err}"))?;

        if bytes.len() > MAX_FILE_BYTES {
            return Err(trf!("\"{file}\" is too large for a plugin", "\"{file}\" é grande demais para um plugin"));
        }
        total += bytes.len();
        if total > MAX_TOTAL_BYTES {
            return Err("o plugin baixado passou do limite de tamanho".to_string());
        }

        let destination = staging.join(&relative);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| trf!("could not create \"{}\": {err}", "não consegui criar \"{}\": {err}", parent.display()))?;
        }
        std::fs::write(&destination, &bytes)
            .map_err(|err| trf!("could not write \"{file}\": {err}", "não consegui escrever \"{file}\": {err}"))?;
    }

    let manifest_path = staging.join("plugin.json");
    if !manifest_path.is_file() {
        return Err(tr("the downloaded plugin has no plugin.json", "o plugin baixado não tem plugin.json").to_string());
    }
    let (manifest, _) = super::read_manifest(&manifest_path)?;
    if manifest.id != entry.id {
        return Err(trf!(
            "the manifest says \"{}\", but the catalog says \"{}\"", "o manifesto diz \"{}\", mas o catálogo diz \"{}\"",
            manifest.id, entry.id
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_decidem_atualizacao() {
        assert!(remote_is_newer("0.4.0", Some("0.3.0")));
        assert!(remote_is_newer("1.0.0", None));
        assert!(remote_is_newer("1.0.0", Some("")));
        assert!(!remote_is_newer("0.3.0", Some("0.3.0")));
        assert!(!remote_is_newer("0.2.9", Some("0.3.0")));
        // fora do semver: qualquer diferença conta
        assert!(remote_is_newer("0.3", Some("0.3.0")));
    }

    #[test]
    fn caminhos_nao_escapam_da_pasta() {
        assert_eq!(
            validate_rel_path("ui/main.js").unwrap(),
            PathBuf::from("ui/main.js")
        );
        for bad in [
            "../x",
            "/etc/passwd",
            "ui\\main.js",
            "C:/x",
            "ui/../../x",
            ".",
        ] {
            assert!(
                validate_rel_path(bad).is_err(),
                "{bad} deveria ser recusado"
            );
        }
    }

    #[test]
    fn id_da_loja_vira_pasta_segura() {
        assert!(validate_store_id("ip-guardian").is_ok());
        assert!(validate_store_id("meu_plugin2").is_ok());
        for bad in ["", "../x", "IP-Guardian", "a/b", "a.b", "a b"] {
            assert!(
                validate_store_id(bad).is_err(),
                "{bad} deveria ser recusado"
            );
        }
    }

    #[test]
    fn catalogo_precisa_apontar_para_a_pasta_do_id() {
        let ok = Entry {
            id: "relatorio".into(),
            name: "Relatório".into(),
            version: "0.1.0".into(),
            description: String::new(),
            author: String::new(),
            permissions: Vec::new(),
            dir: "plugins/relatorio".into(),
            files: vec!["plugin.json".into()],
        };
        assert!(validate_entry(&ok).is_ok());

        let mut wrong_dir = ok.clone();
        wrong_dir.dir = "plugins/outro".into();
        assert!(validate_entry(&wrong_dir).is_err());

        let mut empty = ok;
        empty.files.clear();
        assert!(validate_entry(&empty).is_err());
    }

    #[test]
    fn copia_recursiva_preserva_arquivos() {
        let base = std::env::temp_dir().join(format!("st-copy-{}", now_ms()));
        let from = base.join("de");
        std::fs::create_dir_all(from.join("ui")).unwrap();
        std::fs::write(from.join("plugin.json"), "{}").unwrap();
        std::fs::write(from.join("ui/main.js"), "ok()").unwrap();

        let to = base.join("para");
        copy_tree(&from, &to).unwrap();
        assert_eq!(
            std::fs::read_to_string(to.join("plugin.json")).unwrap(),
            "{}"
        );
        assert_eq!(
            std::fs::read_to_string(to.join("ui/main.js")).unwrap(),
            "ok()"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn rename_com_retry_move_a_pasta() {
        let base = std::env::temp_dir().join(format!("st-rename-{}", now_ms()));
        let from = base.join("a");
        std::fs::create_dir_all(from.join("ui")).unwrap();
        std::fs::write(from.join("ui/index.html"), "oi").unwrap();

        let to = base.join("b");
        rename_with_retry(&from, &to).await.unwrap();
        assert!(!from.exists());
        assert!(to.join("ui/index.html").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Teste de rede: baixa o catálogo público e instala o relatório numa pasta
    /// temporária, duas vezes (a segunda troca a versão já instalada).
    /// Rode com `cargo test -- --ignored store::`.
    #[tokio::test]
    #[ignore]
    async fn instala_do_github_numa_pasta_temporaria() {
        let dir = std::env::temp_dir().join(format!("sweettorrent-store-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let index = fetch_index().await.expect("catálogo público");
        let entry = index
            .plugins
            .iter()
            .find(|entry| entry.id == "relatorio")
            .expect("relatorio no catálogo")
            .clone();
        install_into(&dir, &entry).await.expect("instalação");
        assert!(dir.join("relatorio/plugin.json").is_file());
        assert!(dir.join("relatorio/ui/index.html").is_file());
        // segunda passada: exercita a troca de uma versão já instalada
        install_into(&dir, &entry).await.expect("atualização");
        assert!(dir.join("relatorio/plugin.json").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
