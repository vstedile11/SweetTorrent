# librqbit 9.1.0 — fork local do SweetTorrent

Copiado de `librqbit-9.1.0` do crates.io (`src/`, `Cargo.toml`, `build.rs`).
Os fixtures de teste (`resources/`) e o webui (`webui/`, só com a feature `webui`)
foram omitidos; nada disso é usado no build da biblioteca.

Usado pelo SweetTorrent 1.2.0 via `[patch.crates-io]` em
`src-tauri/Cargo.toml`, com `librqbit-core = "=9.1.0"` preso à mesma versão.

## Patch (único)

`src/api.rs`

- `use bitvec::prelude::BitCount as _;`
- `pub struct PieceMapView { total_pieces, pieces, have, sources, common }`
- `impl Session { pub fn api_piece_map(&self, idx, buckets) -> anyhow::Result<PieceMapView> }`
  — peças de cada coluna, quantas já temos e quantos peers conectados
  anunciaram cada peça (média por coluna).

`src/torrent_state/live/mod.rs`

- `use bitvec::prelude::BitCount as _;`
- `impl TorrentStateLive { pub fn peer_piece_ranks(&self, ranks: &mut [u8]) }`
  — percorre `self.peers.states` (DashMap) e conta `count_ones()` do bitfield
  de cada peer em cada coluna. Somente leitura, sem locks extras.

`src/stream_connect.rs` + `src/session.rs` (IP Guardian)

- `ConnectionOptions.bind_ip: Option<IpAddr>` — IP de origem para toda saída.
- `StreamConnector::tcp_connect`: com `bind_ip`, o socket TCP nasce `bind()` no
  IP do túnel; família que não bate → `LocalBindAddrMismatch` (nunca fallback).
- `StreamConnectorArgs.bind_ip` propagado em `session.rs`.
- Cliente HTTP de trackers: `local_address(bind_ip)` — announces também amarrados.
- O bind de LISTEN (uTP/DHT/UDP-tracker) já vem por `listen_addr` no engine.

## Correções de motor

`src/file_ops.rs` — `write_chunk`

- `absolute_offset >= file_len` (era `>`): um chunk que começa exatamente no fim
  de um arquivo era atribuído ao arquivo anterior, gravava zero bytes e só então
  ia para o seguinte. Com `>=` o offset cai direto no arquivo certo.
- Chunk que não couber nos arquivos dos metadados agora é erro (antes o resto do
  dado era descartado em silêncio e o hash da peça nunca fechava).

`src/torrent_state/live/mod.rs` — `write_to_disk`

- Falha ao gravar um chunk deixa de ser fatal: o erro é logado, nenhum chunk
  daquela peça é marcado como baixado e a peça volta para a fila. Antes um
  `EBUSY`/`ENOSPC` passageiro matava o torrent (a barra travava em erro até
  reiniciar o app).
- `on_fatal_error` continua sendo o caminho para erros realmente fatais.

`src/piece_tracker.rs` — `try_steal`

- O `can_steal` (trava de escrita da peça) passou a ser filtro na escolha do
  candidato. Antes era checado **depois** de pegar a peça em vôo mais lenta: se
  ela estivesse sendo escrita, o roubo era abandonado por inteiro, mesmo com
  outras peças roubáveis esperando.

`src/piece_tracker.rs` + `src/chunk_tracker.rs` — escolha da peça (`rarest first`)

- Antes: cada `acquire_piece` montava um `Vec` com **todas** as peças da fila
  (`iter_queued_pieces().collect()`) e pegava a primeira que o peer tinha, na
  ordem da fila. Duas consequências: custo O(fila) por peça pedida (fila enorme
  em torrent grande) e todos os peers novos disputando a mesma peça "da moda",
  que é justamente a que os outros já estão pegando — a peça rara ficava sem
  quem a busque até o fim do torrent.
- Agora `ChunkTracker::first_queued_piece` (parar na primeira aceita, sem `Vec`)
  e `ChunkTracker::rarest_queued_pieces` (passada única O(fila) mantendo as `n`
  mais raras, via as `n` primeiras posições do vetor).
- `PieceTracker.ordering` (`PieceOrdering::Fifo | RarestFirst`) e
  `AcquireRequest.piece_rarity` (quantos peers têm cada peça). As conexões
  iniciais do torrent (`peers <= RAREST_PEERS` = 16) usam `RarestFirst` e
  conferem só `RAREST_CANDIDATES` = 64 peças da fila; as seguintes seguem a
  fila — o passe O(fila) não se repete em cada um dos 500 peers.
- O roubo (10x/3x) e as peças de stream continuam com a prioridade de antes.

## Correções no app (não no fork)

`src/engine.rs` — sobreposição do store em memória

- `persist` tirava o store (`mem::take`) antes de gravar; durante a gravação —
  segundos, num store grande — `snapshot`/`enforce_seed_limits`/`set_tags` viam
  um store **vazio** e criavam entradas novas com `or_default()`. O próximo
  `persist` gravava esse store mutilado por cima: pausa do usuário, regras de
  semeadura, tags e `added_at` se perdiam se você pausasse um torrent
  justamente na janela da gravação.
- Agora o store em gravação fica em `Engine::in_flight` e é lido como
  sobreposição (`entry_view`) por quem lê; `entry_or_new` só cria entrada
  depois de olhar os dois.
- `persist` passou a rodar em `spawn_blocking` (o `sync_all` bloqueia a thread e
  a chamada é de dentro do runtime).
- `enforce_seed_limits` parou de ler só os minutos já gravados: usa
  `elapsed.max(persisted * 60)`, então o limite de tempo não atrasa até 59 s.
- Os leitores passaram a usar `entry_for(handle)` (hash do handle →
  `entry_clone`), então "em gravação" e "em memória" são vistos do mesmo jeito
  em todos os caminhos: pausa, retomada, regras e tags.

## Gancho de testes

`src/lib.rs` — `pub mod test_api` (só com `#[cfg(any(test, feature =
"internal-test-api"))]`), feature `internal-test-api` em `Cargo.toml`.

- O `cfg(test)` do crate não vale quando ele é compilado como dependência, e o
  `cargo test` dentro do diretório vendado não compila no Windows (dependências
  de dev que o app não usa). Com a feature, os testes do app
  (`src-tauri/src/vendor_engine_tests.rs`) exercitam as regras internas.
- Módulos que ganharam `pub`: `bitv_factory`, `file_ops`, `piece_tracker`,
  `type_aliases` (`FilePriorities`), além dos reexports de `Piece`,
  `ChunkTracker`, `FileInfo` e `BitV`.
- `AcquireRequest` ganhou o campo `piece_rarity`; qualquer literal de teste
  precisa preenchê-lo (`|_| 0` desliga o rarity e reproduz a fila pura).

## Como reaplicar ao subir de versão

1. Copie `src/` + `Cargo.toml` + `build.rs` da nova versão do crates.io por cima.
2. Reaplique os trechos acima (as âncoras continuam as mesmas).
3. Rode `cargo test --offline` em `src-tauri` — os testes do fork vivem em
   `src/vendor_engine_tests.rs` e cobrem `write_chunk`, `try_steal` e o
   rarity-first (`rarest_first_reserves_what_fewer_peers_have`).

## Por que existe

O librqbit não expõe o bitfield dos peers publicamente (`TorrentStateLive.peers`
é privado e `PeerStates` é `pub(crate)`), então disponibilidade por peça não é
possível sem o patch. `api_dump_haves` (peças que nós temos) já é público.