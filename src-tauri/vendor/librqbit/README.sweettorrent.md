# librqbit 9.1.0 — fork local do SweetTorrent

Copiado de `librqbit-9.1.0` do crates.io (`src/`, `Cargo.toml`, `build.rs`).
Os fixtures de teste (`resources/`) e o webui (`webui/`, só com a feature `webui`)
foram omitidos; nada disso é usado no build da biblioteca.

## Patch (único)

`src/api.rs`

- `use bitvec::prelude::BitCount as _;`
- `pub struct PieceMapView { total_pieces, pieces, have, availability }`
- `impl Session { pub fn api_piece_map(&self, idx, buckets) -> anyhow::Result<PieceMapView> }`
  — peças de cada coluna, quantas já temos e quantos peers conectados
  anunciaram cada peça (média por coluna).

`src/torrent_state/live/mod.rs`

- `use bitvec::prelude::BitCount as _;`
- `impl TorrentStateLive { pub fn peer_piece_counts(&self, columns, total_pieces) -> Vec<u32> }`
  — percorre `self.peers.states` (DashMap) e conta `count_ones()` do bitfield
  de cada peer em cada coluna. Somente leitura, sem locks extras.

`src/stream_connect.rs` + `src/session.rs` (IP Guardian)

- `ConnectionOptions.bind_ip: Option<IpAddr>` — IP de origem para toda saída.
- `StreamConnector::tcp_connect`: com `bind_ip`, o socket TCP nasce `bind()` no
  IP do túnel; família que não bate → `LocalBindAddrMismatch` (nunca fallback).
- `StreamConnectorArgs.bind_ip` propagado em `session.rs`.
- Cliente HTTP de trackers: `local_address(bind_ip)` — announces também amarrados.
- O bind de LISTEN (uTP/DHT/UDP-tracker) já vem por `listen_addr` no engine.

## Como reaplicar ao subir de versão

1. Copie `src/` + `Cargo.toml` + `build.rs` da nova versão do crates.io por cima.
2. Reaplique os dois trechos acima (as âncoras continuam as mesmas).
3. `cargo check` em `src-tauri`.

## Por que existe

O librqbit não expõe o bitfield dos peers publicamente (`TorrentStateLive.peers`
é privado e `PeerStates` é `pub(crate)`), então disponibilidade por peça não é
possível sem o patch. `api_dump_haves` (peças que nós temos) já é público.