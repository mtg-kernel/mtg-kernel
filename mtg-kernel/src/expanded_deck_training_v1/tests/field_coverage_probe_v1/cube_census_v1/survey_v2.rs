//! The Cube survey program: random Cube games on dealt decks, fully recorded.
//!
//! `tools/cube_v1/SURVEY_FORMATS.md` is the binding text for every file that
//! this module reads or writes. The result reader and the deck rebuild in
//! `tools/cube_v1/` are written from the same text and share no code with it.

mod crash_check;
mod inputs;
mod play;
mod rehearsal;
mod run;
mod stop_row;

use super::super::super::uniform_selector_tests::flat_v9_policy;
use super::*;
use crate::cube_b_census_v1::A2_CAPS;
use crate::cube_seed_guard_v1::CubeSeedLockV1;
use std::cell::{Cell, RefCell};

/// The stack limit of the Cube training. Every game has it, and no deal can ask
/// for another one.
const MAX_STACK_OBJECTS: u32 = A2_CAPS.max_stack_objects.expect("a limit");

/// A game that passed every start check.
#[derive(Debug)]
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

/// Plays one game to its end, as `play::play_game` does.
type Play<'a> =
    dyn Fn(&FrozenPlayPolicyV1, &Game, &mut LedgerSink<'_>) -> Result<Played, String> + Sync + 'a;

/// What a permit is checked against, and what plays its games. The real entry
/// uses [`Program::real`] as it is. Tests replace single parts.
struct Program<'a> {
    base: &'a FrozenPlayPolicyV1,
    lock: CubeSeedLockV1<'a>,
    /// `(name, group)` rows of the real Cube list, which no rehearsal may use.
    real_rows: BTreeSet<(String, String)>,
    /// Where the workers of a crash check hand over their rows. Empty unless the
    /// start script of a crash check started the program.
    pipes: RefCell<Vec<crash_check::Pipe>>,
    /// Whether this is a hosted job, where only a rehearsal may run.
    hosted: bool,
    executable: PathBuf,
    play: &'a Play<'a>,
    /// Games dealt so far.
    dealt: Cell<u64>,
}

impl<'a> Program<'a> {
    fn real(base: &'a FrozenPlayPolicyV1) -> Result<Self, String> {
        Ok(Self {
            base,
            lock: CUBE_SEED_LOCK_V1,
            real_rows: inputs::real_rows()?,
            pipes: RefCell::new(crash_check::pipes()?),
            hosted: ["CI", "GITHUB_ACTIONS"]
                .iter()
                .any(|name| std::env::var_os(name).is_some()),
            executable: std::env::current_exe().map_err(err)?,
            play: &play::play_game,
            dealt: Cell::new(0),
        })
    }
}

/// One run, from its permit to `finished.json`.
fn execute(program: &Program<'_>, permit: &Path, sha256: &str) -> Result<(), String> {
    let started = inputs::start(program, permit, sha256)?;
    if program.pipes.borrow().is_empty() {
        run::play_all(program, started)
    } else {
        crash_check::play_all(program, started)
    }
}

/// Section 1 of the text. `serde_json` keeps an object's keys sorted. Digests
/// use the parent module's `sha`.
fn canonical(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("a JSON value serializes")
}
