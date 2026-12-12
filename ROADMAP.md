# Roadmap — SweetTorrent 1.2.0

## Pontos para correções

### Motor (fork do librqbit)

**`check_piece` roda dentro da seção de gravação**
`src-tauri/vendor/librqbit/src/torrent_state/live/mod.rs` → `write_to_disk`:
quando a peça fica completa, o hash é conferido relendo a peça inteira em disco
**antes** de liberar a trava da peça, e a semáfora de blocking tem 8 permissões
por padrão. Mover a verificação para um spawn próprio libera a peça e as outras
gravações no meio-tempo. Ficou de fora por não haver teste de regressão para o
caminho de falha.

**Janela de requisição por peer**
`peer_connection.rs`: `max_request_window` = 128 chunks (2 MB com peças de
16 KiB). Em enlace rápido com RTT alto o peer espera o "have" antes de pedir
mais; 256–512 costuma subir a taxa. Precisa de medição antes de mudar.

**Número de peers por torrent**
O padrão do app é 500 (`DEFAULT_PEERS_PER_TORRENT`); o librqbit sozinho usa
128. Vale estudar limite por tipo de rede (ex.: menos em proxy).

### App

**`npm run tauri dev` e a pasta de plugins**
Em desenvolvimento a pasta lida é a do projeto (`plugins/`), então instalar
pela loja grava no repositório. É intencional e documentado no `PLUGINS.md`;
cuidado ao commitar.

## Funcionalidades novas (candidatas)

- **Streaming de vídeo**: o fork já tem `torrent_state/streaming.rs` e o
  `AcquireRequest` prioriza as peças do stream. Falta a interface: escolher um
  arquivo de vídeo e abrir num player local.
- **IP Guardian**: modo por horário/perfil de rede (o plugin já expõe
  adaptadores; falta automação no host).
- **Whats new**: usar as notas da release no modal de atualização.

## Feito em 1.2.0

- Sair pela bandeja **grava o store** antes de encerrar. Era o caminho normal de
  saída (fechar a janela só esconde) e tudo que estava só na memória — pausa,
  tags, regras de semeadura — ia embora sem aviso.
- Atualização instalada é a que a pílula mostrou: o clique não refaz a consulta.
- Escolha de peça **rarity-first** para as primeiras conexões do torrent
  (`RAREST_PEERS`), sem montar um `Vec` com a fila inteira por pedido.
- Store em memória sobreposto pelo que está **em gravação**
  (`Engine::in_flight`): pausa, regras e tags não se perdem mais na janela do
  `persist`.
- Limite de tempo de semeadura conta o minuto **em andamento**, não só o que já
  foi gravado.
- SweetTorrent Link (servidor web local com senha, HTTP/HTTPS).
- Tema claro/escuro/sistema; arrastar-e-soltar com pré-visualização.
- Reparo do encoding duplicado (UTF-8 de um arquivo lido como cp1252 e regravado)
  que corrompeu comentários, textos com acento e o teste de URL local de arquivos.
