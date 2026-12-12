//! Testes das regras do fork do librqbit (`src-tauri/vendor/librqbit`).
//!
//! O crate vendado não compila sozinho no Windows (`cargo test` nele puxa
//! dependências que o build do app não usa), então os testes que precisam do
//! ambiente real ficam aqui e chegam aos módulos internos pelo gancho
//! `test_api` do `lib.rs` do fork.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

use librqbit::ByteBufOwned;
use librqbit::{
    file_ops::FileOps,
    storage::TorrentStorage,
    test_api::{
        BitV, ChunkTracker, Piece,
        file_info::FileInfo,
        piece_tracker::{AcquireRequest, AcquireResult, PieceOrdering, PieceTracker},
        type_aliases::{BF, FileInfos, FilePriorities},
    },
};
use librqbit_core::lengths::{ChunkInfo, Lengths, ValidPieceIndex};
use librqbit_core::torrent_metainfo::{
    TorrentMetaV1File, TorrentMetaV1Info, ValidatedTorrentMetaV1Info,
};

const PIECE_LEN: u32 = 16384;

fn peer(id: u8) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, id)), 6881)
}

/// Um arquivo `test.dat` de `pieces` peças, todas selecionadas, nada baixado.
fn tracker_with(pieces: u32) -> (PieceTracker, FileInfos, FilePriorities) {
    let lengths = Lengths::new(PIECE_LEN as u64 * pieces as u64, PIECE_LEN).unwrap();
    let bf_len = lengths.piece_bitfield_bytes();

    let mut selected = BF::from_boxed_slice(vec![0u8; bf_len].into_boxed_slice());
    for i in 0..pieces as usize {
        selected.set(i, true);
    }
    let have = BF::from_boxed_slice(vec![0u8; bf_len].into_boxed_slice());

    let file_infos: FileInfos = vec![FileInfo {
        relative_filename: "test.dat".into(),
        offset_in_torrent: 0,
        len: PIECE_LEN as u64 * pieces as u64,
        piece_range: 0..pieces,
        attrs: Default::default(),
    }];

    let chunks = ChunkTracker::new(have.into_dyn(), selected, lengths, &file_infos).unwrap();
    let priorities: FilePriorities = (0..file_infos.len()).collect();
    (PieceTracker::new(chunks), file_infos, priorities)
}

fn reserve(
    tracker: &mut PieceTracker,
    files: &FileInfos,
    pri: &FilePriorities,
    who: SocketAddr,
) -> ValidPieceIndex {
    match tracker.acquire_piece(AcquireRequest {
        peer: who,
        peer_avg_time: None,
        priority_pieces: std::iter::empty(),
        file_priorities: pri,
        file_infos: files,
        peer_has_piece: |_| true,
        can_steal: |_| true,
        piece_rarity: |_| 0,
    }) {
        AcquireResult::Reserved(p) => p,
        r => panic!("esperava uma peça reservada, veio {r:?}"),
    }
}

/// Sem ordenação por raridade a fila é a mesma peça "da moda" para todo mundo:
/// o peer pega sempre a primeira. Com `RarestFirst` ele pega o que quase
/// ninguém tem (e o torrent termina em vez de travar numa peça que só um peer
/// morto tinha).
#[test]
fn rarest_first_reserves_what_fewer_peers_have() {
    let (mut tracker, files, pri) = tracker_with(8);
    // Raridade: peça 3 é a única que só um peer tem; o resto está em todos.
    let rarity = |p: ValidPieceIndex| match p.get() {
        3 => 1,
        _ => 9,
    };

    let fifo = reserve(&mut tracker, &files, &pri, peer(1));
    assert_eq!(fifo.get(), 0, "a fila começa na peça 0");

    // Agora a peça 0 já está em vôo: a rara continua na fila.
    tracker.ordering = PieceOrdering::RarestFirst;
    let rarest = reserve_with_rarity(&mut tracker, &files, &pri, peer(2), rarity);
    assert_eq!(rarest.get(), 3, "a peça rara vem antes da peça da moda");

    // Sem o peer ter a peça rara, a escolha volta para a fila normal.
    tracker.ordering = PieceOrdering::RarestFirst;
    let refused = tracker.acquire_piece(AcquireRequest {
        peer: peer(3),
        peer_avg_time: None,
        priority_pieces: std::iter::empty(),
        file_priorities: &pri,
        file_infos: &files,
        peer_has_piece: |p| p.get() != 3,
        can_steal: |_| true,
        piece_rarity: rarity,
    });
    match refused {
        AcquireResult::Reserved(p) => assert_ne!(p.get(), 3, "não tem a rara: fila normal"),
        r => panic!("esperava reservar da fila, veio {r:?}"),
    }
}

fn reserve_with_rarity(
    tracker: &mut PieceTracker,
    files: &FileInfos,
    pri: &FilePriorities,
    who: SocketAddr,
    rarity: impl Fn(ValidPieceIndex) -> u8,
) -> ValidPieceIndex {
    match tracker.acquire_piece(AcquireRequest {
        peer: who,
        peer_avg_time: None,
        priority_pieces: std::iter::empty(),
        file_priorities: pri,
        file_infos: files,
        peer_has_piece: |_| true,
        can_steal: |_| true,
        piece_rarity: rarity,
    }) {
        AcquireResult::Reserved(p) => p,
        r => panic!("esperava uma peça reservada, veio {r:?}"),
    }
}

///
/// (A fila vem antes do roubo na ordem de aquisição; por isso, aqui, todas as
/// peças já estão em vôo — é essa a situação em que a peça travada aparecia.)
#[test]
fn a_locked_piece_does_not_hide_the_stealable_ones() {
    let (mut tracker, files, pri) = tracker_with(2);
    let a = peer(1);
    let b = peer(2);

    let first = reserve(&mut tracker, &files, &pri, a);
    let second = reserve(&mut tracker, &files, &pri, a);
    assert_ne!(first, second);
    assert_eq!(tracker.inflight_count(), 2, "nada mais na fila");

    // A primeira reserva é a mais antiga (a busca chega nela primeiro) e é a
    // que vamos travar. O sono é só para as duas passarem do limiar de roubo.
    std::thread::sleep(Duration::from_millis(5));

    let result = tracker.acquire_piece(AcquireRequest {
        peer: b,
        peer_avg_time: Some(Duration::from_millis(1)),
        priority_pieces: std::iter::empty(),
        file_priorities: &pri,
        file_infos: &files,
        peer_has_piece: |_| true,
        can_steal: |p| p != first,
        piece_rarity: |_| 0,
    });

    match result {
        AcquireResult::Stolen { piece, from_peer } => {
            assert_eq!(piece, second, "a peça travada não pode esconder a outra");
            assert_eq!(from_peer, a);
        }
        r => panic!("esperava roubo da segunda peça, veio {r:?}"),
    }
    assert_eq!(
        tracker.get_inflight(first).map(|i| i.peer),
        Some(a),
        "a peça travada continua com quem a estava baixando"
    );
}

/// Um storage de mentira que só guarda os arquivos em memória.
#[derive(Default)]
struct MemoryStorage {
    files: Vec<Vec<u8>>,
}

impl TorrentStorage for MemoryStorage {
    fn init(
        &mut self,
        _: &librqbit::ManagedTorrentShared,
        _: &librqbit::TorrentMetadata,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        let file = &self.files[file_id];
        let start = offset as usize;
        buf.copy_from_slice(&file[start..start + buf.len()]);
        Ok(())
    }

    fn pwrite_all(&self, _: usize, _: u64, _: &[u8]) -> anyhow::Result<()> {
        // `FileOps` grava por `pwrite_all_vectored`.
        unreachable!("a gravação tem que ser vetorizada")
    }

    fn pwrite_all_vectored(
        &self,
        file_id: usize,
        offset: u64,
        bufs: [std::io::IoSlice<'_>; 2],
    ) -> anyhow::Result<usize> {
        let written = bufs[0].len() + bufs[1].len();
        // O trait só dá `&self`, mas o buffer é do teste: escrever nele é o
        // equivalente ao arquivo em disco.
        let at = self.files[file_id].as_ptr() as *mut u8;
        let mut pos = offset as usize;
        let first: &[u8] = bufs[0].as_ref();
        let second: &[u8] = bufs[1].as_ref();
        for data in [first, second] {
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), at.add(pos), data.len()) };
            pos += data.len();
        }
        Ok(written)
    }

    fn remove_file(&self, _: usize, _: &std::path::Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove_directory_if_empty(&self, _: &std::path::Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn ensure_file_length(&self, _: usize, _: u64) -> anyhow::Result<()> {
        Ok(())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        anyhow::bail!("não usado no teste")
    }
}

/// Dois arquivos de uma peça inteira cada (`CHUNK_SIZE` = tamanho da peça),
/// com o storage em memória já zerado.
fn two_files_one_whole_piece_each() -> (ValidatedTorrentMetaV1Info<ByteBufOwned>, FileInfos) {
    let info = TorrentMetaV1Info::<ByteBufOwned> {
        files: Some(vec![
            TorrentMetaV1File {
                attr: None,
                length: PIECE_LEN as u64,
                path: vec![b"a.bin".as_slice().into()],
                sha1: None,
                symlink_path: None,
            },
            TorrentMetaV1File {
                attr: None,
                length: PIECE_LEN as u64,
                path: vec![b"b.bin".as_slice().into()],
                sha1: None,
                symlink_path: None,
            },
        ]),
        piece_length: PIECE_LEN,
        pieces: ByteBufOwned::default(),
        ..Default::default()
    };
    let torrent = info.validate().expect("torrent de teste válido");
    let files: FileInfos = torrent
        .iter_file_details_ext()
        .map(|fd| FileInfo {
            relative_filename: fd.details.filename.to_pathbuf(),
            offset_in_torrent: fd.offset,
            len: fd.details.len,
            piece_range: fd.pieces,
            attrs: fd.details.attrs(),
        })
        .collect();
    (torrent, files)
}

/// Gravar um chunk cujo começo cai exatamente na divisa de dois arquivos tem
/// que ir para o segundo arquivo. Com o `>` no lugar de `>=` na busca do
/// arquivo inicial, o começo do chunk era atribuído ao arquivo anterior e a
/// gravação saía com zero bytes.
#[test]
fn a_chunk_that_starts_at_a_file_boundary_is_written_to_the_next_file() {
    let (torrent, files) = two_files_one_whole_piece_each();
    let storage = MemoryStorage {
        files: (0..2).map(|_| vec![0u8; PIECE_LEN as usize]).collect(),
    };
    let file_ops = FileOps::new(&torrent, &storage, &files);

    let lengths = torrent.lengths();
    let second_piece = lengths.validate_piece_index(1).unwrap();
    // Metade da peça 1: o primeiro byte depois de `a.bin`.
    let chunk = ChunkInfo {
        piece_index: second_piece,
        chunk_index: 0,
        absolute_index: 987, // não usado pela gravação
        size: PIECE_LEN,
        offset: 0,
    };
    assert_eq!(
        lengths.piece_offset(second_piece),
        PIECE_LEN as u64,
        "a peça 1 começa exatamente na divisa dos arquivos"
    );

    let data = vec![7u8; chunk.size as usize];
    let piece = Piece::from_data(chunk.piece_index.get(), chunk.offset, &data);
    file_ops
        .write_chunk(peer(9), &piece, &chunk)
        .expect("gravar a peça 1");

    assert!(
        storage.files[0].iter().all(|b| *b == 0),
        "o primeiro arquivo não pode receber nada"
    );
    assert!(
        storage.files[1].iter().all(|b| *b == 7),
        "a peça 1 é o segundo arquivo inteiro"
    );
}
