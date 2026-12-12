//! Recheck de integridade sem redownload.
//!
//! O librqbit 9 não expõe "recheck": o caminho real (o mesmo do e2e test do
//! crate) é arquivar o torrent e re-adicioná-lo. A verificação em si é o
//! `FileOps::initial_check` do próprio motor, que lê o disco e compara com os
//! hashes das pieces — nada é reinventado aqui.
//!
//! O que este módulo faz é a parte que falta para o recheck ser útil: antes de
//! re-adicionar, ele mede o que existe no disco e reporta ao usuário. Assim a
//! interface pode dizer "nada foi encontrado, o download vai recomeçar" em
//! vez de fingir que terminou.

use std::path::{Path, PathBuf};

use librqbit::FileInfos;

/// Resultado de olhar a pasta antes de mandar o motor rechecar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecheckPreview {
    pub folder: PathBuf,
    /// Soma dos tamanhos dos arquivos do torrent que existem no disco.
    pub present_bytes: u64,
    /// Arquivos do torrent que não existem (caminhos relativos).
    pub missing: Vec<String>,
    /// Arquivos que existem mas estão menores que o esperado.
    pub incomplete: Vec<String>,
    /// Tamanho total que o torrent deveria ocupar.
    pub total_bytes: u64,
}

/// Mede o que existe no disco para os arquivos informados.
pub fn inspect_folder(folder: &Path, file_infos: &FileInfos) -> anyhow::Result<RecheckPreview> {
    if !folder.exists() {
        anyhow::bail!(trf!(
            "the folder {} no longer exists; choose where to save before rechecking",
            "a pasta {} não existe mais; escolha onde salvar antes de rechecar",
            folder.display()
        ));
    }

    let mut present_bytes = 0u64;
    let mut missing = Vec::new();
    let mut incomplete = Vec::new();
    let mut total_bytes = 0u64;

    for file in file_infos.iter() {
        total_bytes += file.len;
        // padding é preenchimento virtual, nunca está no disco
        if file.attrs.padding {
            continue;
        }
        let name = file.relative_filename.to_string_lossy().into_owned();
        match std::fs::metadata(folder.join(&file.relative_filename)) {
            Ok(meta) if meta.is_file() => {
                let on_disk = meta.len().min(file.len);
                present_bytes += on_disk;
                if on_disk < file.len {
                    incomplete.push(name);
                }
            }
            _ => missing.push(name),
        }
    }

    Ok(RecheckPreview {
        folder: folder.to_path_buf(),
        present_bytes,
        missing,
        incomplete,
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::tr;

    #[test]
    fn missing_folder_is_reported_clearly() {
        let dir = std::env::temp_dir().join("sweettorrent-recheck-inexistente");
        let _ = std::fs::remove_dir_all(&dir);
        let err = inspect_folder(&dir, &FileInfos::new()).unwrap_err();
        assert!(format!("{err}").contains(tr("no longer exists", "não existe")), "{err}");
    }
}
