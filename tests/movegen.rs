use rust_tsume::board::Board;
use rust_tsume::movegen::{
    is_attacked, is_attacked_bruteforce, piece_attacks_square, piece_destinations,
};
use rust_tsume::piece::Color;

fn random_sfen(seed: u64) -> String {
    const PIECES: [&str; 28] = [
        "P", "L", "N", "S", "G", "B", "R", "K", "+P", "+L", "+N", "+S", "+B", "+R", "p", "l", "n",
        "s", "g", "b", "r", "k", "+p", "+l", "+n", "+s", "+b", "+r",
    ];
    let mut state = seed;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    let mut ranks = Vec::new();
    for _ in 0..9 {
        let mut rank = String::new();
        for _ in 0..9 {
            if next() % 3 == 0 {
                rank.push_str(PIECES[next() % PIECES.len()]);
            } else {
                rank.push('1');
            }
        }
        ranks.push(rank);
    }
    format!("{} b - 1", ranks.join("/"))
}

#[test]
fn bitboard_attack_queries_match_geometric_reference() {
    for seed in 1..=64u64 {
        let sfen = random_sfen(seed);
        let board = Board::from_sfen_unchecked(&sfen).unwrap();
        for from in 0..81u8 {
            let Some(piece) = board.squares[from as usize] else {
                continue;
            };
            let dests = piece_destinations(&board, from, piece);
            for target in 0..81u8 {
                if target == from {
                    continue;
                }
                if board.squares[target as usize].is_some_and(|p| p.color == piece.color) {
                    continue;
                }
                assert_eq!(
                    piece_attacks_square(&board, from, piece, target),
                    dests.contains(&target),
                    "seed={seed} from={from} target={target} piece={piece:?} sfen={sfen}"
                );
            }
        }
        for target in 0..81u8 {
            for by in [Color::Black, Color::White] {
                assert_eq!(
                    is_attacked(&board, target, by),
                    is_attacked_bruteforce(&board, target, by),
                    "seed={seed} target={target} by={by:?} sfen={sfen}"
                );
            }
        }
    }
}
