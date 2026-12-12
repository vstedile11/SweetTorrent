# Release (atualizações via Tauri Updater + GitHub Releases)

Este projeto usa **Tauri Updater v2** com endpoint:
`https://github.com/vstedile11/SweetTorrent/releases/latest/download/latest.json`

## Chaves de assinatura (já configuradas)
- Chave pública está em `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`).
- Chave privada (mantenha em segredo, **não commite**): `C:\Users\vicente\.tauri\sweettorrent.key`
- Chave pública local (cópia): `C:\Users\vicente\.tauri\sweettorrent.key.pub`

## Antes de cada build de release (Windows, PowerShell)
1. Ajuste a versão em **todos** os arquivos abaixo (precisam ser iguais):
   - `package.json` → `"version": "X.Y.Z"`
   - `package-lock.json` → `"version"` na raiz e em `packages.""` (as duas
     primeiras entradas do arquivo; **não** mexa nas versões de dependências)
   - `src-tauri/Cargo.toml` → `version = "X.Y.Z"`
   - `src-tauri/tauri.conf.json` → `"version": "X.Y.Z"`

   O `src-tauri/Cargo.lock` acompanha sozinho no próximo `cargo` (a entrada
   `name = "sweettorrent"` é atualizada pelo próprio Cargo).

2. Defina as variáveis de ambiente com a chave privada (a chave atual é protegida por senha):
   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "C:\Users\vicente\.tauri\sweettorrent.key" -Raw
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "<senha-da-chave>"
   ```

3. Gere o build:
   ```bash
   npm run tauri build
   ```

4. Colete os artefatos em `src-tauri/target/release/bundle/` (ex.: NSIS em `nsis/`, MSI em `msi/`).
   O Tauri com `createUpdaterArtifacts: true` gera os arquivos necessários para o updater (incluindo artefatos assinados). **Confira o conteúdo gerado**: geralmente há arquivos `.nsis.zip`/`.nsis.zip.sig` (ou equivalentes por plataforma) e o `latest.json` — verifique no diretório do bundle o que foi produzido e o que o `latest.json` referencia.

## Publicar no GitHub (manual)
1. Crie uma **Release** no repositório `vstedile11/SweetTorrent` com tag `vX.Y.Z` (ex.: `v1.2.0`) e marque como **Latest**.
2. Anexe **todos os arquivos** que o `latest.json` aponta (instaladores/zip assinados + `.sig`) e o próprio `latest.json`. O endpoint do app é `.../releases/latest/download/latest.json`, então o arquivo `latest.json` precisa estar disponível nesse caminho da release latest.
3. Publique a release.

## Base atual
- Versão no repositório: **1.2.0** (ainda não publicada).
- Última release publicada: **v1.1.0**.
- O app checa atualização ao abrir; a versão instalada vem de
  `CARGO_PKG_VERSION` (`get_app_version`), então o número exibido na interface
  é o do `src-tauri/Cargo.toml`.

## Observações
- Se você **não quiser publicar código-fonte** no GitHub, ainda pode usar um repositório (público ou com releases acessíveis conforme sua conta) apenas para hospedar Releases/assets. Para atualização funcionar para usuários, a URL do `latest.json` precisa ser acessível publicamente.
- O app checa atualização ao abrir (via plugin updater). Se encontrar versão nova, mostra o botão **ATUALIZAR** no topo; ao clicar, baixa e instala (modo passive no Windows).
- O `npm run tauri build` também recompila o fork do motor
  (`src-tauri/vendor/librqbit`); se você mexeu no fork, rode
  `cargo test --offline` em `src-tauri` antes de gerar o instalador.
