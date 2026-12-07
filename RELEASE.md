# Release (atualizações via Tauri Updater + GitHub Releases)

Este projeto usa **Tauri Updater v2** com endpoint:
`https://github.com/vstedile11/SweetTorrent/releases/latest/download/latest.json`

## Chaves de assinatura (já configuradas)
- Chave pública está em `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`).
- Chave privada (mantenha em segredo, **não commite**): `C:\Users\vicente\.tauri\sweettorrent.key`
- Chave pública local (cópia): `C:\Users\vicente\.tauri\sweettorrent.key.pub`

## Antes de cada build de release (Windows, PowerShell)
1. Ajuste a versão **nos três arquivos** (devem ser iguais):
   - `package.json` → `"version": "X.Y.Z"`
   - `src-tauri/Cargo.toml` → `version = "X.Y.Z"`
   - `src-tauri/tauri.conf.json` → `"version": "X.Y.Z"`

2. Defina a variável de ambiente com a chave privada:
   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "C:\Users\vicente\.tauri\sweettorrent.key" -Raw
   # Se a chave tiver senha (não é o caso aqui), defina também:
   # $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "sua_senha"
   ```

3. Gere o build:
   ```bash
   npm run tauri build
   ```

4. Colete os artefatos em `src-tauri/target/release/bundle/` (ex.: NSIS em `nsis/`, MSI em `msi/`).
   O Tauri com `createUpdaterArtifacts: true` gera os arquivos necessários para o updater (incluindo artefatos assinados). **Confira o conteúdo gerado**: geralmente há arquivos `.nsis.zip`/instaladores e o `latest.json` em alguma pasta de saída do updater — verifique no diretório do bundle o que foi produzido e o que o `latest.json` referencia.

## Publicar no GitHub (manual)
1. Crie uma **Release** no repositório `vstedile11/SweetTorrent` com tag `vX.Y.Z` (ex.: `v0.1.1`) e marque como **Latest**.
2. Anexe **todos os arquivos** que o `latest.json` aponta (e o próprio `latest.json`, se ele for gerado separadamente). O endpoint do app é `.../releases/latest/download/latest.json`, então o arquivo `latest.json` precisa estar disponível nesse caminho da release latest.
3. Publique a release.

## Observações
- Se você **não quiser publicar código-fonte** no GitHub, ainda pode usar um repositório (público ou com releases acessíveis conforme sua conta) apenas para hospedar Releases/assets. Para atualização funcionar para usuários, a URL do `latest.json` precisa ser acessível publicamente.
- O app checa atualização ao abrir (via plugin updater). Se encontrar versão nova, mostra o botão **ATUALIZAR** no topo; ao clicar, baixa e instala (modo passive no Windows).
