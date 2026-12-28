//! Print one SFEN per position after checking the entire displayed line.
use ayazume::parse;
use rust_tsume::{board::Move, mudaai::verify_line_modulo};
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut board = parse(&args.next().ok_or("missing SFEN")?, false)?;
    let moves = args
        .map(|s| {
            Move::from_usi(&s)
                .filter(|m| m.to_usi() == s)
                .ok_or_else(|| format!("invalid move {s}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !verify_line_modulo(&board, &moves) {
        return Err("unverified line".into());
    }
    let mut frames = vec![board.to_sfen()];
    for m in moves {
        board = board.apply(m);
        frames.push(board.to_sfen());
    }
    println!("{}", frames.join("\n"));
    Ok(())
}
