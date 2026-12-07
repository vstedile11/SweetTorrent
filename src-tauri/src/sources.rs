//! Reconhece o que o sistema entrega ao app: magnet, caminho de .torrent ou
//! argumentos de linha de comando. Nada aqui inventa torrents: só classifica.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// Uma fonte pronta para ser adicionada ao motor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum TorrentSource {
    /// Link magnet completo (magnet:?xt=urn:btih:...).
    #[serde(rename = "magnet")]
    Magnet(String),
    /// Arquivo .torrent no disco.
    #[serde(rename = "file")]
    TorrentFile(PathBuf),
}

impl TorrentSource {
    pub fn value(&self) -> String {
        match self {
            TorrentSource::Magnet(link) => link.clone(),
            TorrentSource::TorrentFile(path) => path.to_string_lossy().into_owned(),
        }
    }

    /// Chave de duplicidade: dois arquivos/links iguais apontam para o mesmo torrent.
    pub fn dedupe_key(&self) -> String {
        self.value().trim().to_lowercase()
    }
}

/// Um magnet só vale se tiver um hash utilizável: 40 hex (v1) ou um
/// multihash btmh (v2). Assim "magnet:?xt=urn:btih:curto" é recusado.
fn is_magnet(text: &str) -> bool {
    let text = text.trim();
    if text.len() < 45 || !text[..8].eq_ignore_ascii_case("magnet:?") {
        return false;
    }

    text.split(|c| c == '&' || c == '?')
        .filter_map(|part| part.strip_prefix("xt=urn:"))
        .any(|hash| {
            if let Some(v1) = hash.strip_prefix("btih:") {
                // base32 (32 chars) ou hex (40 chars)
                let body = v1.split('&').next().unwrap_or(v1);
                return (body.len() == 40 && body.chars().all(|c| c.is_ascii_hexdigit()))
                    || (body.len() == 32
                        && body
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() && !c.is_ascii_uppercase()));
            }
            if let Some(v2) = hash.strip_prefix("btmh:") {
                let body = v2.split('&').next().unwrap_or(v2);
                return body.len() > 20 && body.chars().all(|c| c.is_ascii_alphanumeric());
            }
            false
        })
}

fn is_torrent_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("torrent"))
        .unwrap_or(false)
}

/// Interpreta um argumento (linha de comando ou item solto).
pub fn parse_source(raw: &str) -> Option<TorrentSource> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    if is_magnet(raw) {
        return Some(TorrentSource::Magnet(raw.to_string()));
    }
    let path = PathBuf::from(raw);
    if is_torrent_file(&path) {
        return Some(TorrentSource::TorrentFile(path));
    }
    None
}

/// Fontes recebidas do sistema (arrastar-e-soltar, "abrir com", CLI).
/// Mantém a ordem e remove repetições.
pub fn parse_sources<I, S>(raw: I) -> Vec<TorrentSource>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<TorrentSource> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for item in raw {
        if let Some(source) = parse_source(item.as_ref()) {
            let key = source.dedupe_key();
            if !seen.contains(&key) {
                seen.push(key);
                out.push(source);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c";

    #[test]
    fn accepts_magnets_and_torrent_files() {
        let magnet = format!("magnet:?xt=urn:btih:{HASH}&dn=Ubuntu");
        assert_eq!(parse_source(&magnet), Some(TorrentSource::Magnet(magnet.clone())));

        let file = parse_source(r"C:\Users\eu\Downloads\ubuntu.torrent").unwrap();
        assert!(matches!(file, TorrentSource::TorrentFile(_)));

        // maiúsculas e .TORRENT também valem
        assert!(parse_source("D:/x/Ubuntu.TORRENT").is_some());
    }

    #[test]
    fn rejects_what_is_not_a_torrent() {
        assert!(parse_source("").is_none());
        assert!(parse_source("https://example.com/arquivo.zip").is_none());
        assert!(parse_source("C:/Users/eu/foto.jpg").is_none());
        // texto que só parece magnet não passa
        assert!(parse_source("magnet:?xt=urn:btih:curto").is_none());
        assert!(parse_source("magnet:?").is_none());
    }

    #[test]
    fn keeps_order_and_drops_duplicates() {
        let a = format!("magnet:?xt=urn:btih:{HASH}");
        let sources = parse_sources([
            a.clone(),
            "nao-e-torrent.zip".to_string(),
            a.to_uppercase(),
            r"C:\t\b.torrent".to_string(),
        ]);
        assert_eq!(sources.len(), 2, "um magnet e um arquivo");
        assert!(matches!(sources[0], TorrentSource::Magnet(_)));
        assert!(matches!(sources[1], TorrentSource::TorrentFile(_)));
    }
}
