# librqbit

A fully featured, easy to use torrent downloading library used as a backbone of [rqbit](https://github.com/ikatson/rqbit).

## Basic example
See [examples on GitHub](https://github.com/ikatson/rqbit/tree/main/crates/librqbit/examples).

## Documentation
[librqbit at docs.rs](https://docs.rs/librqbit/latest/librqbit/)

---

## Nota local (SweetTorrent)

Esta cópia é um **fork do 9.1.0** usado pelo SweetTorrent 1.2.0. Ela não é a
versão de upstream: tem correções de gravação, roubo de peça e ordem de escolha
(`rarest first`), além do gancho de testes.

- O registro completo dos patches está em
  [`README.sweettorrent.md`](README.sweettorrent.md) — leia antes de subir a
  versão do librqbit.
- Os testes do fork rodam pelo app: `cargo test --offline` em `src-tauri`
  (arquivo `src/vendor_engine_tests.rs`).
- As invariantes internas do estado ao vivo estão em
  [`src/torrent_state/live/STATE.md`](src/torrent_state/live/STATE.md).