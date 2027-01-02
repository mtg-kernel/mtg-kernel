//! Prints the decks that the stated deck rule builds from uniform drafts of a
//! cube list, one deck per line.
//!
//! `cargo run --release -p mtg-kernel --features eternal-fixtures --example
//! cube_builder_decks_v1 -- CUBE_LIST GAP_RECORD FENCE_RECORD`
//!
//! The three files are those of every draft ([`CubePool::from_json_texts`]).
//! Drafts 0 to 999 each have eight uniform pickers, and each of the eight
//! seats builds its deck by the rule. That gives 8,000 lines, in the order of
//! the drafts and of the seats. A line holds the 40 card names of one deck
//! with a tab between them, a card with several copies once for each copy.
//!
//! The same files give the same bytes. So two builds of the kernel agree on
//! packs, picks and decks if they print the same.
//!
//! The text comes only after the last deck is built. Wrong arguments, an
//! unusable file or a failed draft print one line on standard error instead,
//! and the exit code is 2. The pickers and the deck rule are fixtures;
//! nothing here plays or trains.
use mtg_kernel::cube_b_census_v1::{seed, SeedPart};
use mtg_kernel::cube_draft_v1::{uniform_draft_and_build, CubePool};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

pub const USAGE: &str = "usage: cube_builder_decks_v1 CUBE_LIST GAP_RECORD FENCE_RECORD";
const DRAFTS: u64 = 1000;

/// The text for these files and this many drafts, or why there is none.
pub fn deck_lines(files: &[PathBuf], drafts: u64) -> Result<String, String> {
    let [cube_list, gap_record, fence_record] = files else {
        return Err(USAGE.to_owned());
    };
    let read = |file: &PathBuf| {
        std::fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))
    };
    let pool = CubePool::from_json_texts(
        &read(cube_list)?,
        &read(gap_record)?,
        Some(&read(fence_record)?),
    )
    .map_err(|error| error.to_string())?;
    let mut lines = String::new();
    for draft in 0..drafts {
        let draft_seed = seed(&[
            SeedPart::Str("golden"),
            SeedPart::Str("draft"),
            SeedPart::Int(draft),
        ]);
        // The deck rule refuses every deck that does not have 40 cards.
        let (_, decks) = uniform_draft_and_build(&pool, draft_seed)
            .map_err(|error| format!("draft {draft}: {error}"))?;
        for deck in decks {
            let names: Vec<&str> = deck
                .entries
                .iter()
                .flat_map(|row| std::iter::repeat_n(row.name.as_str(), row.count as usize))
                .collect();
            lines.push_str(&names.join("\t"));
            lines.push('\n');
        }
    }
    Ok(lines)
}

fn main() -> ExitCode {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let printed = deck_lines(&files, DRAFTS).and_then(|lines| {
        let mut out = std::io::stdout().lock();
        out.write_all(lines.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|error| format!("standard output: {error}"))
    });
    match printed {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("cube_builder_decks_v1: {message}");
            ExitCode::from(2)
        }
    }
}
