# SweetTorrent
More than a torrent client for Windows computers. 
Made in rust with librqbit.

<img width="1919" height="1027" alt="image" src="https://github.com/user-attachments/assets/d4ba9847-e3ee-44a2-8e8e-d70ed0f07b98" />

Cliente BitTorrent para Windows com interface SwiftUI-like em React + Tauri 2.
O motor é um **fork local do [librqbit](https://github.com/ikatson/rqbit) 9.1.0**
(`src-tauri/vendor/librqbit`), com correções próprias — veja
[`README.sweettorrent.md`](src-tauri/vendor/librqbit/README.sweettorrent.md).

Versão atual: **1.2.0**

## O que tem

- **Biblioteca** com barra de progresso, velocidade por torrent, ratio, tags,
  busca e ordenação; painel de detalhes com arquivos, trackers e mapa de peças.
- **Fila de downloads** (`maxActiveDownloads`) e **regras de semeadura**
  (ratio e/ou tempo) por torrent, com pausa automática ao bater o limite.
- **Magnet links, arquivos `.torrent` e links `magnet:` do sistema**; arrastar
  e soltar com pré-visualização antes de baixar (escolha de arquivos).
- **DHT, LSD, uTP, IPv6, UPnP, proxy e blocklist** configuráveis; limites de
  velocidade globais; porta de escuta própria.
- **IP Guardian**: amarra o motor ao IP de um túnel/VPN com kill-switch. O
  *mecanismo* é do app (Rust); a interface vem do plugin `ip-guardian`.
- **Plugins**: pastas com `plugin.json` + HTML/JS rodando em iframe isolado
  (`sandbox`, origem opaca, CSP sem rede) com API `window.sweet`. Inclui loja
  com catálogo remoto. Veja [`PLUGINS.md`](PLUGINS.md).
- **SweetTorrent Link**: uma página web servida localmente para ver e controlar
  os torrents do navegador ou do celular na mesma rede (senha numérica, HTTP ou
  HTTPS com certificado local).
- **Idioma** PT-BR/EN e **tema** claro/escuro/sistema, inclusos.
- **Atualizações** via Tauri Updater (ver [`RELEASE.md`](RELEASE.md)).

## Requisitos

- Windows 10/11 (WebView2)
- Node.js 18+ e Rust stable (`x86_64-pc-windows-msvc`)

## Desenvolver

```bash
npm install
npm run tauri dev
```

## Testes e verificação

```bash
cd src-tauri
cargo test --offline      # 51 testes (motor, store, fila, semeadura, fork do librqbit)
cargo check --offline
```

No frontend: `npx tsc --noEmit`. Dois testes do motor que dependem de rede
(`adds_magnet_and_resolves_metadata`, `adds_torrent_file_and_reports_metadata`)
ficam marcados como `ignored` por padrão.

## Build de release

Ver [`RELEASE.md`](RELEASE.md) — a versão fica em `package.json`,
`src-tauri/Cargo.toml` e `src-tauri/tauri.conf.json`, e precisa ser a mesma nos
três.

## Estrutura

```
src/                     interface (React + Vite + Tailwind + zustand)
  components/            lista, painel de detalhes, modais, host de plugins
  lib/                   ponte IPC com o motor (invoke) e ponte de plugins
  i18n/                  textos PT-BR / EN
src-tauri/src/           backend Rust
  engine.rs              motor: sessão, store, fila, semeadura, snapshot
  commands.rs            comandos IPC expostos à interface
  link.rs                servidor web do SweetTorrent Link (axum)
  guardian.rs            IP Guardian: bind de saída e kill-switch
  plugins/               manifesto, API, execução e loja de plugins
  recheck.rs             recheck de integridade sem redownload
src-tauri/vendor/librqbit/  fork do motor (patches documentados)
```

## Documentação

| Arquivo | Assunto |
| --- | --- |
| [`PLUGINS.md`](PLUGINS.md) | manifesto, API `window.sweet`, loja e segurança de plugins |
| [`RELEASE.md`](RELEASE.md) | build assinado e publicação no GitHub |
| [`ROADMAP.md`](ROADMAP.md) | próximos pontos de correção e funcionalidades |
| [`src-tauri/vendor/librqbit/README.sweettorrent.md`](src-tauri/vendor/librqbit/README.sweettorrent.md) | patches do fork do motor |
