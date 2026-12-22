//! The Cube survey program: random Cube games on dealt decks, fully recorded.
//!
//! `tools/cube_v1/SURVEY_FORMATS.md` is the binding text for every file that
//! this module reads or writes. The result reader and the deck rebuild in
//! `tools/cube_v1/` are written from the same text and share no code with it.

mod inputs;
mod play;
mod run;
mod stop_row;

use super::*;

/// A game that passed every start check.
struct Game {
    index: u64,
    episode: ExpandedEpisodeV1,
}

/// What a finished game leaves besides its ledger rows.
struct Played {
    /// Its row of `games.jsonl`.
    game: Value,
    /// Its row of `stops.jsonl`, unless the game ended naturally.
    stop: Option<Value>,
}

/// Takes one canonical ledger row, without a line break, as soon as its choice
/// is confirmed.
type LedgerSink<'a> = dyn FnMut(&[u8]) -> Result<(), String> + 'a;

/// Section 1 of the text. `serde_json` keeps an object's keys sorted. Digests
/// use the parent module's `sha`.
fn canonical(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("a JSON value serializes")
}
