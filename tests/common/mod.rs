//! Which optimal lines are variations, read off the full list of them.
use std::collections::{BTreeSet, HashMap};

/// Every optimal line of a position with the pieces left in hand.
pub type Lines = BTreeSet<(Vec<String>, u16)>;

fn below<'a>(all: &'a Lines, start: &'a [String]) -> impl Iterator<Item = &'a (Vec<String>, u16)> {
    all.range((start.to_vec(), 0)..)
        .take_while(move |(line, _)| line.starts_with(start))
}

/// The positions one optimal move after `start`.
pub fn next(all: &Lines, start: &[String]) -> BTreeSet<Vec<String>> {
    below(all, start)
        .filter_map(|(line, _)| Some(line.get(..=start.len())?.to_vec()))
        .collect()
}

/// Can the attacker be sure to keep a piece in hand after `start`?
pub fn keeps(all: &Lines, start: &[String]) -> bool {
    let next = next(all, start);
    if next.is_empty() {
        return below(all, start).all(|(_, left)| *left > 0);
    }
    let mut after = next.iter().map(|start| keeps(all, start));
    if start.len().is_multiple_of(2) {
        after.any(|keeps| keeps)
    } else {
        after.all(|keeps| keeps)
    }
}

/// The clean lines that leave `seed` with a reply, if at all, and in which no
/// reply from there on lets the attacker keep a piece.
#[allow(dead_code)]
pub fn variations(all: &Lines, seed: &[String]) -> BTreeSet<Vec<String>> {
    leaving(all, seed, 1)
}

/// The same for the lines that leave `seed` with a check.
#[allow(dead_code)]
pub fn others(all: &Lines, seed: &[String]) -> BTreeSet<Vec<String>> {
    leaving(all, seed, 0)
}

fn leaving(all: &Lines, seed: &[String], side: usize) -> BTreeSet<Vec<String>> {
    let mut known = HashMap::new();
    all.iter()
        .filter(|(line, left)| {
            let first = line.iter().zip(seed).position(|(a, b)| a != b);
            let first = first.unwrap_or(line.len().min(seed.len()));
            *left == 0
                && first % 2 == side
                && (first + 1 - side..line.len()).step_by(2).all(|i| {
                    !*known
                        .entry(line[..=i].to_vec())
                        .or_insert_with(|| keeps(all, &line[..=i]))
                })
        })
        .map(|(line, _)| line.clone())
        .collect()
}

/// The number of ways to defend after `start`: every reply counts, but of
/// equal attacks only the one with the fewest ways to defend.
#[allow(dead_code)]
pub fn ways(all: &Lines, start: &[String]) -> usize {
    let next = next(all, start);
    let ways = next.iter().map(|start| ways(all, start));
    if next.is_empty() {
        1
    } else if start.len().is_multiple_of(2) {
        ways.min().unwrap()
    } else {
        ways.sum()
    }
}
