//! The run folder, the workers and the receipts.
//!
//! Each worker appends its rows to its own files in `parts`, so a crash keeps
//! what was played. At the end one pass copies them, game by game, into the
//! ordered files. `finished.json` comes last, and only after every other file
//! was read back from disk and is what was written.

use super::inputs::Started;
use super::*;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// As in `examples/cube_b_census_v1.rs`: some games need a deep stack.
const WORKER_STACK_BYTES: usize = 256 << 20;

/// The rows that a game leaves, by their place in [`Done::blocks`].
const KINDS: [&str; 3] = ["games", "stops", "ledger"];

/// Size and digest of one file: a row of `finished.json`.
#[derive(Debug, Serialize)]
struct Receipt {
    name: String,
    bytes: u64,
    sha256: String,
}

/// Size and digest of a file as it is on disk.
pub(super) fn measure(path: &Path) -> Result<(u64, String), String> {
    let mut hash = Sha256::new();
    let bytes = File::open(path)
        .and_then(|mut file| io::copy(&mut file, &mut hash))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((bytes, hex(&hash.finalize())))
}

/// A file while it is written. It counts and hashes what it is given, so the
/// file on disk can be compared with that afterwards.
struct NewFile {
    name: String,
    out: BufWriter<File>,
    hash: Sha256,
    bytes: u64,
}

impl NewFile {
    fn create(folder: &Path, name: &str) -> Result<Self, String> {
        let file =
            File::create_new(folder.join(name)).map_err(|error| format!("{name}: {error}"))?;
        Ok(Self {
            name: name.to_owned(),
            out: BufWriter::new(file),
            hash: Sha256::new(),
            bytes: 0,
        })
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.out
            .write_all(bytes)
            .map_err(|error| format!("{}: {error}", self.name))?;
        self.hash.update(bytes);
        self.bytes += bytes.len() as u64;
        Ok(())
    }

    fn close(mut self) -> Result<Receipt, String> {
        self.out
            .flush()
            .map_err(|error| format!("{}: {error}", self.name))?;
        Ok(Receipt {
            name: self.name,
            bytes: self.bytes,
            sha256: hex(&self.hash.finalize()),
        })
    }
}

/// A new run folder, and the receipts of what was written into it.
#[derive(Debug)]
pub(super) struct Folder {
    path: PathBuf,
    receipts: Vec<Receipt>,
}

impl Folder {
    /// Looks for the folder and makes it in one step, so two programs cannot
    /// both get it.
    pub(super) fn create(path: PathBuf) -> Result<Self, String> {
        fs::create_dir(&path).map_err(|error| format!("run folder {}: {error}", path.display()))?;
        Ok(Self {
            path,
            receipts: Vec::new(),
        })
    }

    pub(super) fn write(&mut self, name: &str, value: &Value) -> Result<(), String> {
        let mut file = NewFile::create(&self.path, name)?;
        file.put(&canonical(value))?;
        self.receipts.push(file.close()?);
        Ok(())
    }

    /// The last file before [`Folder::finish`].
    pub(super) fn write_timing(
        &mut self,
        elapsed_ns: u64,
        games: usize,
        workers: usize,
    ) -> Result<(), String> {
        self.write(
            "timing.json",
            &json!({
                "schema": "cube_survey_timing/v1",
                "elapsed_ns": elapsed_ns,
                "games": games,
                "workers": workers,
            }),
        )
    }

    /// Compares every file on disk with its receipt.
    pub(super) fn read_back(&self) -> Result<(), String> {
        for receipt in &self.receipts {
            let (bytes, sha256) = measure(&self.path.join(&receipt.name))?;
            ensure(
                bytes == receipt.bytes && sha256 == receipt.sha256,
                &format!("{} is not on disk as it was written", receipt.name),
            )?;
        }
        Ok(())
    }

    /// Writes `finished.json`, if the folder holds the files with a receipt and
    /// nothing else.
    pub(super) fn finish(mut self) -> Result<(), String> {
        self.receipts.sort_by(|a, b| a.name.cmp(&b.name));
        let mut names = fs::read_dir(&self.path)
            .map_err(err)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(err)?;
        names.sort();
        ensure(
            names
                .iter()
                .eq(self.receipts.iter().map(|receipt| receipt.name.as_str())),
            &format!("the run folder holds other files than its own: {names:?}"),
        )?;
        let finished = json!({"schema": "cube_survey_finished/v1", "files": self.receipts});
        self.write("finished.json", &finished)
    }
}

fn part_name(kind: &str, worker: usize) -> String {
    format!("{kind}-{worker}.jsonl")
}

/// One worker's files in `parts`. Nothing is buffered in the program: a row
/// that was written is still there if the program dies.
struct Part {
    games: File,
    stops: File,
    ledger: File,
}

impl Part {
    fn create(parts: &Path, worker: usize) -> Result<Self, String> {
        let create = |kind: &str| {
            let name = part_name(kind, worker);
            File::create_new(parts.join(&name)).map_err(|error| format!("parts/{name}: {error}"))
        };
        Ok(Self {
            games: create("games")?,
            stops: create("stops")?,
            ledger: create("ledger")?,
        })
    }
}

/// Appends one row and its line break in a single call. Returns their length.
fn append(file: &mut File, row: &[u8]) -> Result<u64, String> {
    let line = [row, b"\n"].concat();
    file.write_all(&line)
        .map_err(|error| format!("a row could not be written: {error}"))?;
    Ok(line.len() as u64)
}

/// One game's rows in one part.
struct Block {
    /// With all line breaks.
    bytes: u64,
    /// What the rows are when they are read again.
    rows: u64,
    sha256: String,
}

impl Block {
    /// Appends the game's only row of this kind, if it has one.
    fn single(file: &mut File, row: Option<&Value>) -> Result<Self, String> {
        let row = row.map(canonical);
        let bytes = match &row {
            Some(row) => append(file, row)?,
            None => 0,
        };
        Ok(Self {
            bytes,
            rows: u64::from(row.is_some()),
            sha256: sha(row.as_deref().unwrap_or_default()),
        })
    }
}

/// A game that was played, and where its rows are.
struct Done {
    index: u64,
    worker: usize,
    /// In the order of [`KINDS`].
    blocks: [Block; 3],
}

/// What all workers use together.
pub(super) struct Shared<'a> {
    pub(super) play: &'a Play<'a>,
    games: &'a [Game],
    /// The next game that nobody has taken.
    next: AtomicUsize,
    /// Set when a worker ends early. The others stop at their next ledger row,
    /// or before their next game.
    failed: AtomicBool,
}

impl<'a> Shared<'a> {
    pub(super) fn new(play: &'a Play<'a>, games: &'a [Game]) -> Self {
        Self {
            play,
            games,
            next: AtomicUsize::new(0),
            failed: AtomicBool::new(false),
        }
    }

    /// An error as soon as a worker has failed.
    pub(super) fn go_on(&self) -> Result<(), String> {
        ensure(
            !self.failed.load(Ordering::Relaxed),
            "stopped, because another worker failed",
        )
    }

    /// The next free game, or `None` if there is none.
    pub(super) fn take(&self) -> Result<Option<&'a Game>, String> {
        self.go_on()?;
        Ok(self.games.get(self.next.fetch_add(1, Ordering::Relaxed)))
    }

    /// Lets each member of the crew work in a thread of its own. Returns what
    /// they bring back and the time in nanoseconds, or the errors of all that
    /// failed.
    pub(super) fn with_crew<C: Send, R: Send>(
        &self,
        crew: Vec<C>,
        work: impl Fn(C) -> Result<R, String> + Sync,
    ) -> Result<(Vec<R>, u64), String> {
        let clock = Instant::now();
        let results: Vec<Result<R, String>> = std::thread::scope(|scope| {
            let work = &work;
            let threads: Vec<_> = crew
                .into_iter()
                .enumerate()
                .map(|(worker, member)| {
                    std::thread::Builder::new()
                        .name(format!("cube-survey-{worker}"))
                        .stack_size(WORKER_STACK_BYTES)
                        .spawn_scoped(scope, move || {
                            let alarm = Alarm(&self.failed);
                            let result = work(member);
                            if result.is_ok() {
                                std::mem::forget(alarm);
                            }
                            result
                        })
                        .inspect_err(|_| self.failed.store(true, Ordering::Relaxed))
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| {
                    thread
                        .map_err(err)?
                        .join()
                        .unwrap_or_else(|panic| Err(format!("panic: {}", panic_message(&*panic))))
                })
                .collect()
        });
        let elapsed_ns = u64::try_from(clock.elapsed().as_nanos()).map_err(err)?;

        let mut brought = Vec::with_capacity(results.len());
        let mut failures = Vec::new();
        for (worker, result) in results.into_iter().enumerate() {
            match result {
                Ok(result) => brought.push(result),
                Err(error) => failures.push(format!("worker {worker}: {error}")),
            }
        }
        ensure(failures.is_empty(), &failures.join("; "))?;
        Ok((brought, elapsed_ns))
    }
}

/// Raised unless a worker ends as it should, so also by a panic.
struct Alarm<'a>(&'a AtomicBool);

impl Drop for Alarm<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// One worker: takes the next free game until there is none. The play loop
/// catches the panics of a game. Any other one, such as a panic of the ledger
/// function, ends the worker and so the run, like a row that cannot be written.
fn work(
    shared: &Shared<'_>,
    base: &FrozenPlayPolicyV1,
    worker: usize,
    mut part: Part,
) -> Result<Vec<Done>, String> {
    let mut done = Vec::new();
    while let Some(game) = shared.take()? {
        let mut ledger_bytes = 0;
        let played = (shared.play)(base, game, &mut |row: &[u8]| {
            shared.go_on()?;
            ledger_bytes += append(&mut part.ledger, row)?;
            Ok(())
        })?;
        let row = &played.game;
        let games = Block::single(&mut part.games, Some(row))?;
        let stops = Block::single(&mut part.stops, played.stop.as_ref())?;
        let (Some(rows), Some(sha256)) = (
            row["ledger_rows"].as_u64(),
            row["ledger_sha256"].as_str().map(str::to_owned),
        ) else {
            return Err(format!("game {}: no ledger totals", game.index));
        };
        ensure(
            row["index"] == game.index && (row["class"] == "natural") == played.stop.is_none(),
            &format!("game {}: its rows do not fit together", game.index),
        )?;
        done.push(Done {
            index: game.index,
            worker,
            blocks: [
                games,
                stops,
                Block {
                    bytes: ledger_bytes,
                    rows,
                    sha256,
                },
            ],
        });
    }
    Ok(done)
}

/// What the workers played, in index order, if that is every game once.
fn in_order(mut done: Vec<Done>, games: &[Game]) -> Result<Vec<Done>, String> {
    done.sort_by_key(|game| game.index);
    ensure(
        done.iter()
            .map(|game| game.index)
            .eq(games.iter().map(|game| game.index)),
        "not every game was played once",
    )?;
    Ok(done)
}

/// Copies one game's rows, without the line break behind the last one, and
/// puts a line break in front if the file already holds rows. Returns the
/// number of rows and their digest. One game's ledger alone can be too large
/// for memory, so it goes piece by piece.
fn copy_block(
    part: &mut impl Read,
    bytes: u64,
    out: &mut NewFile,
) -> Result<(u64, String), String> {
    if bytes > 0 && out.bytes > 0 {
        out.put(b"\n")?;
    }
    let mut hash = Sha256::new();
    let mut rows = u64::from(bytes > 0);
    let mut buffer = vec![0; 1 << 16];
    let mut left = bytes;
    while left > 0 {
        let size = buffer
            .len()
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        part.read_exact(&mut buffer[..size]).map_err(err)?;
        left -= size as u64;
        let mut piece = &buffer[..size];
        if left == 0 {
            piece = piece
                .strip_suffix(b"\n")
                .ok_or("a row in parts has no line break")?;
        }
        rows += piece.iter().filter(|byte| **byte == b'\n').count() as u64;
        hash.update(piece);
        out.put(piece)?;
    }
    Ok((rows, hex(&hash.finalize())))
}

/// Writes one ordered file. `done` is in index order. Every worker took its
/// games in ascending order, so each part is read once from start to end.
fn put_in_order(
    folder: &Path,
    kind: usize,
    workers: usize,
    done: &[Done],
) -> Result<Receipt, String> {
    let name = KINDS[kind];
    let mut parts = (0..workers)
        .map(|worker| {
            let part = part_name(name, worker);
            File::open(folder.join("parts").join(&part))
                .map(BufReader::new)
                .map_err(|error| format!("parts/{part}: {error}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut out = NewFile::create(folder, &format!("{name}.jsonl"))?;
    for game in done {
        let block = &game.blocks[kind];
        let (rows, sha256) = copy_block(&mut parts[game.worker], block.bytes, &mut out)?;
        ensure(
            rows == block.rows && sha256 == block.sha256,
            &format!("{name}: the rows of game {} differ in parts", game.index),
        )?;
    }
    for part in &mut parts {
        let rest = part.read(&mut [0]).map_err(err)?;
        ensure(rest == 0, &format!("{name}: a part holds more rows"))?;
    }
    out.close()
}

/// Plays the games of a permit that passed its start checks, and leaves a
/// finished folder. A stopped game is a row like any other. Only a program or
/// disk that fails ends the run, and then `parts` stays and `finished.json` is
/// missing.
pub(super) fn play_all(program: &Program<'_>, started: Started) -> Result<(), String> {
    let (mut folder, workers, games) = started.into_parts();
    let parts = folder.path.join("parts");
    fs::create_dir(&parts).map_err(err)?;
    let crew = (0..workers)
        .map(|worker| {
            let base = program.base.fork_for_collection_v3()?;
            Ok((worker, base, Part::create(&parts, worker)?))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let shared = Shared::new(program.play, &games);
    let (done, elapsed_ns) = shared.with_crew(crew, |(worker, base, part)| {
        work(&shared, &base, worker, part)
    })?;
    let done = in_order(done.into_iter().flatten().collect(), &games)?;

    for kind in 0..KINDS.len() {
        let receipt = put_in_order(&folder.path, kind, workers, &done)?;
        folder.receipts.push(receipt);
    }
    folder.write_timing(elapsed_ns, games.len(), workers)?;
    folder.read_back()?;
    for worker in 0..workers {
        for kind in KINDS {
            fs::remove_file(parts.join(part_name(kind, worker))).map_err(err)?;
        }
    }
    fs::remove_dir(&parts).map_err(err)?;
    folder.finish()
}

/// The real entry. It is no test of the program: it plays the one run that its
/// permit describes. `tools/cube_v1/survey_launch.py` starts it, and
/// `tools/cube_v1/crash_check.py` for a crash check.
#[test]
#[ignore = "plays the run of CUBE_SURVEY_V2_PERMIT"]
fn cube_survey_v2_run() {
    let variable = |name: &str| {
        std::env::var_os(name).unwrap_or_else(|| panic!("the variable {name} is not set"))
    };
    let permit = PathBuf::from(variable("CUBE_SURVEY_V2_PERMIT"));
    let sha256 = variable("CUBE_SURVEY_V2_PERMIT_SHA256");
    let sha256 = sha256.to_str().expect("a digest is plain text");
    let base = flat_v9_policy();
    let result = Program::real(&base).and_then(|program| execute(&program, &permit, sha256));
    match result {
        Err(error) if std::env::var_os(crash_check::PIPES).is_some() => crash_check::fail(&error),
        result => result.unwrap_or_else(|error| panic!("{error}")),
    }
}

mod tests {
    use super::super::rehearsal::{names_in, program, read_json, unchanged, Case, Kit};
    use super::*;
    use crate::test_temp_dir_v1::TempTestDir;
    use std::sync::{Barrier, Mutex};
    use std::time::Duration;

    const GAMES: u64 = 11;

    /// What a finished folder holds.
    const FINISHED: [&str; 7] = [
        "finished.json",
        "games.jsonl",
        "ledger.jsonl",
        "start_checks.json",
        "started.json",
        "stops.jsonl",
        "timing.json",
    ];

    /// What a run leaves that ends while it plays.
    const BROKEN_OFF: [&str; 3] = ["parts", "start_checks.json", "started.json"];

    /// The ledger of a stand-in game: 0 to 3 rows. In game 5 each row is longer
    /// than the copy buffer.
    fn ledger(index: u64) -> Vec<Vec<u8>> {
        let text = "x".repeat(if index == 5 { 100_000 } else { 10 });
        (0..(index + 2) % 4)
            .map(|step| canonical(&json!({"index": index, "step": step, "text": text})))
            .collect()
    }

    /// The other rows of a stand-in game. Games 1, 4, 7 and 10 stop.
    fn rows(index: u64) -> Played {
        let ledger = ledger(index);
        let class = if index % 3 == 1 { "panic" } else { "natural" };
        Played {
            game: json!({
                "index": index,
                "class": class,
                "ledger_rows": ledger.len(),
                "ledger_sha256": sha(&ledger.join(&b'\n')),
            }),
            stop: (class != "natural").then(|| json!({"index": index, "class": class})),
        }
    }

    /// Stands in for the play loop. The pauses mix up the order in which the
    /// workers finish their games.
    fn stand_in(
        _: &FrozenPlayPolicyV1,
        game: &Game,
        sink: &mut LedgerSink<'_>,
    ) -> Result<Played, String> {
        assert_eq!(game.episode.seed, 1000 + game.index);
        std::thread::sleep(Duration::from_millis(game.index * 7 % 5));
        for row in ledger(game.index) {
            sink(&row)?;
        }
        Ok(rows(game.index))
    }

    fn case_with(base: &FrozenPlayPolicyV1, workers: u64) -> Case {
        let mut kit = Kit::made_up(base, 1000, GAMES);
        kit.permit["workers"] = json!(workers);
        kit.write(&unchanged)
    }

    fn run(base: &FrozenPlayPolicyV1, case: &Case, play: &Play<'_>) -> Result<(), String> {
        execute(&program(base, play), &case.permit, &case.sha256)
    }

    /// Rows as a part holds them.
    fn lines(rows: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
        rows.into_iter()
            .flat_map(|row| [row.as_slice(), b"\n"].concat())
            .collect()
    }

    #[test]
    fn issue1342_survey_run_gives_the_same_files_for_every_worker_count() {
        let base = flat_v9_policy();
        // The rows in order, made without workers or parts.
        let played: Vec<Played> = (0..GAMES).map(rows).collect();
        let games: Vec<Vec<u8>> = played.iter().map(|game| canonical(&game.game)).collect();
        let stops: Vec<Vec<u8>> = played
            .iter()
            .filter_map(|game| game.stop.as_ref().map(canonical))
            .collect();
        let ledger: Vec<Vec<u8>> = (0..GAMES).flat_map(ledger).collect();
        let mut checks = None;
        // Among twelve workers, at least one gets no game.
        for workers in [1, 2, 4, 8, 12] {
            let case = case_with(&base, workers);
            run(&base, &case, &stand_in).unwrap();
            assert_eq!(names_in(&case.run), FINISHED);
            let read = |name: &str| fs::read(case.run.join(name)).unwrap();
            for (name, rows) in [
                ("games.jsonl", &games),
                ("stops.jsonl", &stops),
                ("ledger.jsonl", &ledger),
            ] {
                assert!(
                    read(name) == rows.join(&b'\n'),
                    "{name} with {workers} workers"
                );
            }
            let own = read("start_checks.json");
            assert!(own == *checks.get_or_insert_with(|| own.clone()));

            let files: Vec<Value> = FINISHED[1..]
                .iter()
                .map(|name| {
                    let bytes = read(name);
                    json!({"name": name, "bytes": bytes.len(), "sha256": sha(&bytes)})
                })
                .collect();
            let finished = json!({"schema": "cube_survey_finished/v1", "files": files});
            assert!(read("finished.json") == canonical(&finished));
            let timing = read_json(&case.run.join("timing.json"));
            let elapsed_ns = timing["elapsed_ns"].as_u64().unwrap();
            assert!(elapsed_ns > 0);
            assert_eq!(
                timing,
                json!({
                    "schema": "cube_survey_timing/v1",
                    "elapsed_ns": elapsed_ns,
                    "games": GAMES,
                    "workers": workers,
                })
            );
        }
    }

    #[test]
    fn issue1342_survey_run_repeats_only_the_first_game() {
        let base = flat_v9_policy();
        let mut kit = Kit::made_up(&base, 1000, GAMES);
        kit.permit["phase"] = json!("repeat");
        let case = kit.write(&unchanged);
        run(&base, &case, &stand_in).unwrap();
        assert_eq!(names_in(&case.run), FINISHED);
        for (name, rows) in [
            ("games.jsonl", vec![canonical(&rows(0).game)]),
            ("stops.jsonl", Vec::new()),
            ("ledger.jsonl", ledger(0)),
        ] {
            let bytes = fs::read(case.run.join(name)).unwrap();
            assert!(bytes == rows.join(&b'\n'), "{name}");
        }
        assert_eq!(read_json(&case.run.join("timing.json"))["games"], 1);
    }

    #[test]
    fn issue1342_survey_run_keeps_the_rows_of_a_worker_that_dies() {
        fn dies(
            base: &FrozenPlayPolicyV1,
            game: &Game,
            sink: &mut LedgerSink<'_>,
        ) -> Result<Played, String> {
            if game.index == 4 {
                sink(&ledger(4)[0])?;
                panic!("no more games");
            }
            stand_in(base, game, sink)
        }
        let base = flat_v9_policy();
        let case = case_with(&base, 1);
        let refused = run(&base, &case, &dies).unwrap_err();
        assert_eq!(refused, "worker 0: panic: no more games");
        assert_eq!(names_in(&case.run), BROKEN_OFF);
        let last = ledger(4).swap_remove(0);
        for (name, rows) in [
            (
                "games-0.jsonl",
                lines((0..4).map(|index| canonical(&rows(index).game))),
            ),
            (
                "stops-0.jsonl",
                lines((0..4).filter_map(|index| rows(index).stop.as_ref().map(canonical))),
            ),
            (
                "ledger-0.jsonl",
                lines((0..4).flat_map(ledger).chain([last.clone()])),
            ),
        ] {
            let bytes = fs::read(case.run.join("parts").join(name)).unwrap();
            assert!(bytes == rows, "{name}");
        }

        // With more workers, nobody can say which rows there are. But each is
        // whole, and the last one of the dying worker is there.
        let case = case_with(&base, 4);
        let refused = run(&base, &case, &dies).unwrap_err();
        assert!(refused.contains(": panic: no more games"), "{refused}");
        assert_eq!(names_in(&case.run), BROKEN_OFF);
        let whole: BTreeSet<Vec<u8>> = (0..GAMES).flat_map(ledger).collect();
        let mut kept = BTreeSet::new();
        for worker in 0..4 {
            let part = case.run.join("parts").join(part_name("ledger", worker));
            for line in fs::read(part)
                .unwrap()
                .split_inclusive(|byte| *byte == b'\n')
            {
                kept.insert(line.strip_suffix(b"\n").unwrap().to_vec());
            }
        }
        assert!(kept.is_subset(&whole) && kept.contains(&last));
    }

    #[test]
    fn issue1342_survey_run_ends_when_a_row_cannot_be_written() {
        /// Game 0 has no room for its first row. The other games never end by
        /// themselves.
        fn full(
            _: &FrozenPlayPolicyV1,
            game: &Game,
            sink: &mut LedgerSink<'_>,
        ) -> Result<Played, String> {
            if game.index == 0 {
                return Err("no room".to_owned());
            }
            for _ in 0..60_000 {
                sink(b"{}")?;
                std::thread::sleep(Duration::from_millis(1));
            }
            panic!("game {} was not stopped", game.index)
        }
        let base = flat_v9_policy();
        let case = case_with(&base, 2);
        let refused = run(&base, &case, &full).unwrap_err();
        for says in [": no room", ": stopped, because another worker failed"] {
            assert!(refused.contains(says), "{refused}");
        }
        assert_eq!(names_in(&case.run), BROKEN_OFF);

        // A file that is open only for reading takes no row.
        let folder = TempTestDir::new_v1("cube-survey-part");
        let path = folder.join("part");
        fs::write(&path, b"old").unwrap();
        let refused = append(&mut File::open(&path).unwrap(), b"new").unwrap_err();
        assert!(
            refused.starts_with("a row could not be written: "),
            "{refused}"
        );
    }

    /// Game 0 fails while the other worker plays game 1. That worker ends its
    /// game all the same, and must not begin another one.
    #[test]
    fn issue1342_survey_run_begins_no_game_after_a_failure() {
        let (both, begun) = (Barrier::new(2), Mutex::new(Vec::new()));
        let play = |_: &FrozenPlayPolicyV1,
                    game: &Game,
                    sink: &mut LedgerSink<'_>|
         -> Result<Played, String> {
            begun.lock().unwrap().push(game.index);
            if game.index < 2 {
                both.wait();
            }
            if game.index == 0 {
                return Err("no room".to_owned());
            }
            // A refused row is the sign that the other worker has failed.
            for _ in 0..60_000 {
                if sink(b"{}").is_err() {
                    return Ok(rows(game.index));
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            panic!("game {} was not stopped", game.index)
        };
        let base = flat_v9_policy();
        let case = case_with(&base, 2);
        let refused = run(&base, &case, &play).unwrap_err();
        let mut begun = begun.into_inner().unwrap();
        begun.sort();
        assert_eq!(begun, [0, 1], "{refused}");
        for says in [": no room", ": stopped, because another worker failed"] {
            assert!(refused.contains(says), "{refused}");
        }
        assert_eq!(names_in(&case.run), BROKEN_OFF);
    }

    #[test]
    fn issue1342_survey_run_misses_no_game_and_takes_none_twice() {
        let base = flat_v9_policy();
        let case = Kit::made_up(&base, 1000, 3).write(&unchanged);
        let program = program(&base, &stand_in);
        let (_, _, games) = inputs::start(&program, &case.permit, &case.sha256)
            .unwrap()
            .into_parts();
        // What the workers bring back together, one after the other.
        let played = |indexes: &[u64]| {
            let block = || Block {
                bytes: 0,
                rows: 0,
                sha256: String::new(),
            };
            let done = indexes.iter().map(|&index| Done {
                index,
                worker: 0,
                blocks: [block(), block(), block()],
            });
            in_order(done.collect(), &games)
        };
        let whole = played(&[0, 2, 1]).unwrap();
        assert!(whole.iter().map(|game| game.index).eq(0..3));
        for wrong in [&[0, 2][..], &[1, 2], &[0, 1], &[0, 1, 1, 2], &[]] {
            let refused = played(wrong).err();
            assert_eq!(refused.as_deref(), Some("not every game was played once"));
        }
    }

    /// If the real play loop took this for a panic of the game, the run would
    /// end well, with one more stopped game.
    #[test]
    fn issue1342_survey_run_ends_when_the_ledger_panics() {
        /// In game 1 the third row panics.
        fn panics(
            base: &FrozenPlayPolicyV1,
            game: &Game,
            sink: &mut LedgerSink<'_>,
        ) -> Result<Played, String> {
            let mut calls = 0;
            play::play_game(base, game, &mut |row: &[u8]| {
                calls += 1;
                assert!(game.index != 1 || calls < 3, "the ledger broke");
                sink(row)
            })
        }
        let base = flat_v9_policy();
        let case = case_with(&base, 1);
        let refused = run(&base, &case, &panics).unwrap_err();
        assert_eq!(refused, "worker 0: panic: the ledger broke");
        assert_eq!(names_in(&case.run), BROKEN_OFF);
        let indexes = |kind: &str| -> Vec<u64> {
            let part = case.run.join("parts").join(part_name(kind, 0));
            fs::read(part)
                .unwrap()
                .split_inclusive(|byte| *byte == b'\n')
                .map(|row| serde_json::from_slice::<Value>(row).unwrap()["index"].as_u64())
                .collect::<Option<_>>()
                .unwrap()
        };
        // Game 0 is whole. Game 1 left the rows that were written before.
        assert_eq!(indexes("games"), [0]);
        assert!(!indexes("stops").contains(&1));
        let ledger = indexes("ledger");
        assert_eq!(ledger.iter().filter(|index| **index == 1).count(), 2);
        assert!(ledger.is_sorted() && ledger[0] == 0);
    }

    #[test]
    fn issue1342_survey_run_finds_foreign_files_and_overwrites_none() {
        let base = flat_v9_policy();
        for (name, says) in [
            ("started.json", "started.json is not on disk as "),
            ("start_checks.json", "start_checks.json is not on disk as "),
            ("games.jsonl", "games.jsonl: "),
            ("stops.jsonl", "stops.jsonl: "),
            ("ledger.jsonl", "ledger.jsonl: "),
            ("timing.json", "timing.json: "),
            ("finished.json", "the run folder holds other files "),
            ("notes.txt", "the run folder holds other files "),
        ] {
            let case = case_with(&base, 2);
            let path = case.run.join(name);
            // Something else writes this file while the games are played.
            let intruded = |base: &FrozenPlayPolicyV1,
                            game: &Game,
                            sink: &mut LedgerSink<'_>|
             -> Result<Played, String> {
                if game.index == 0 {
                    fs::write(&path, b"foreign").unwrap();
                }
                stand_in(base, game, sink)
            };
            let refused = run(&base, &case, &intruded).unwrap_err();
            assert!(refused.starts_with(says), "{refused}");
            assert_eq!(fs::read(&path).unwrap(), b"foreign");
            let finished = names_in(&case.run).contains(&"finished.json".to_owned());
            assert_eq!(finished, name == "finished.json");
        }
    }

    /// The file keeps its length, so only its digest shows the change.
    #[test]
    fn issue1342_survey_run_finds_one_changed_byte() {
        let base = flat_v9_policy();
        for name in ["started.json", "start_checks.json"] {
            let case = case_with(&base, 1);
            let path = case.run.join(name);
            let changed = |base: &FrozenPlayPolicyV1,
                           game: &Game,
                           sink: &mut LedgerSink<'_>|
             -> Result<Played, String> {
                if game.index == 0 {
                    let mut bytes = fs::read(&path).unwrap();
                    *bytes.last_mut().unwrap() ^= 1;
                    fs::write(&path, bytes).unwrap();
                }
                stand_in(base, game, sink)
            };
            let refused = run(&base, &case, &changed).unwrap_err();
            assert_eq!(refused, format!("{name} is not on disk as it was written"));
            assert!(!case.run.join("finished.json").exists());
        }
    }

    /// The last game has no ledger row of its own, so nothing is written over
    /// this one.
    #[test]
    fn issue1342_survey_run_finds_a_row_of_no_game() {
        let base = flat_v9_policy();
        let case = case_with(&base, 1);
        let part = case.run.join("parts").join(part_name("ledger", 0));
        let more = |base: &FrozenPlayPolicyV1,
                    game: &Game,
                    sink: &mut LedgerSink<'_>|
         -> Result<Played, String> {
            if game.index == GAMES - 1 {
                assert!(ledger(game.index).is_empty());
                let mut part = File::options().append(true).open(&part).unwrap();
                append(&mut part, b"{}").unwrap();
            }
            stand_in(base, game, sink)
        };
        let refused = run(&base, &case, &more).unwrap_err();
        assert_eq!(refused, "ledger: a part holds more rows");
        assert!(!case.run.join("finished.json").exists());
    }

    #[test]
    fn issue1342_survey_run_refuses_rows_that_do_not_fit_together() {
        /// A game, what is wrong with its rows, and what the run says then.
        type Wrong = (u64, fn(&mut Played), &'static str);
        let base = flat_v9_policy();
        let edits: [Wrong; 7] = [
            (
                3,
                |played| played.game["ledger_rows"] = json!(2),
                "ledger: the rows of game 3 differ in parts",
            ),
            (
                3,
                |played| played.game["ledger_sha256"] = json!("0".repeat(64)),
                "ledger: the rows of game 3 differ in parts",
            ),
            (
                3,
                |played| played.game["ledger_rows"] = Value::Null,
                "worker 0: game 3: no ledger totals",
            ),
            (
                3,
                |played| played.game["index"] = json!(4),
                "worker 0: game 3: its rows do not fit together",
            ),
            (
                3,
                |played| played.stop = Some(json!({})),
                "worker 0: game 3: its rows do not fit together",
            ),
            (
                4,
                |played| played.stop = None,
                "worker 0: game 4: its rows do not fit together",
            ),
            (
                4,
                |played| played.game["class"] = json!("natural"),
                "worker 0: game 4: its rows do not fit together",
            ),
        ];
        for (index, edit, says) in edits {
            let edited = |base: &FrozenPlayPolicyV1,
                          game: &Game,
                          sink: &mut LedgerSink<'_>|
             -> Result<Played, String> {
                let mut played = stand_in(base, game, sink)?;
                if game.index == index {
                    edit(&mut played);
                }
                Ok(played)
            };
            let case = case_with(&base, 1);
            assert_eq!(run(&base, &case, &edited).unwrap_err(), says);
            assert!(!case.run.join("finished.json").exists());
        }
    }
}
