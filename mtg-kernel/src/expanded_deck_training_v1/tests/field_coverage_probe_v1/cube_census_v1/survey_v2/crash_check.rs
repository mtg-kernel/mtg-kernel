//! A crash check: games as in a survey, whose rows are never put into a file.
//!
//! Section 6.1 of the text. Each worker hands its rows to the start script,
//! `tools/cube_v1/crash_check.py`, through a pipe of its own. The script lets
//! the survey's reader check them and throws them away.
//!
//! In test builds the engine prints a line at many halts, and some of these
//! lines name a card. So the script also reads all that the program prints, and
//! keeps only a few known lines. The one that [`fail`] prints is one of them.

use super::inputs::Started;
use super::run::Shared;
use super::*;
use std::fs::{File, Metadata};
use std::io::{self, BufWriter, Write};

/// The start script puts the paths of its pipes here, one for each worker. The
/// launcher of a survey takes every `MTG_` variable away, so it never starts a
/// crash check by accident.
pub(super) const PIPES: &str = "MTG_CUBE_CRASH_CHECK";

/// Where one worker hands over its rows.
pub(super) type Pipe = Box<dyn Write + Send>;

/// The pipes of the start script, or none if it did not start the program.
pub(super) fn pipes() -> Result<Vec<Pipe>, String> {
    let Some(paths) = std::env::var_os(PIPES) else {
        return Ok(Vec::new());
    };
    let mut known = BTreeSet::new();
    std::env::split_paths(&paths)
        .map(|path| {
            let refuse = |error: io::Error| format!("pipe {}: {error}", path.display());
            let pipe = File::options().write(true).open(&path).map_err(refuse)?;
            let id = pipe_id(&pipe.metadata().map_err(refuse)?);
            ensure(
                id.is_some_and(|id| known.insert(id)),
                "a crash check hands its rows only to pipes, and each worker has its own",
            )?;
            Ok(Box::new(pipe) as Pipe)
        })
        .collect()
}

/// What tells a pipe from every other one. A file, a terminal and the null
/// device have none.
#[cfg(unix)]
fn pipe_id(file: &Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    file.file_type().is_fifo().then(|| (file.dev(), file.ino()))
}

/// The start script only runs on Linux.
#[cfg(not(unix))]
fn pipe_id(_: &Metadata) -> Option<(u64, u64)> {
    None
}

/// Ends a crash check that failed. This is no panic: a panic is an error of the
/// program, and a full disk is not.
pub(super) fn fail(error: &str) -> ! {
    eprintln!("cube-crash-check: {}", error.replace('\n', " "));
    std::process::exit(1)
}

fn put(pipe: &mut impl Write, word: &str, rest: &[u8]) -> io::Result<()> {
    [word.as_bytes(), b" ", rest, b"\n"]
        .iter()
        .try_for_each(|piece| pipe.write_all(piece))
}

/// One worker: takes the next free game until there is none. For each it hands
/// over the line `begin INDEX`, then the rows that a survey keeps, each behind
/// its word. The game row is the last one.
fn work(shared: &Shared<'_>, base: &FrozenPlayPolicyV1, pipe: Pipe) -> Result<(), String> {
    let lost = |error: io::Error| format!("a row could not be handed over: {error}");
    let mut pipe = BufWriter::new(pipe);
    while let Some(game) = shared.take()? {
        put(&mut pipe, "begin", game.index.to_string().as_bytes()).map_err(lost)?;
        // If the program dies, only this line says which game was running.
        pipe.flush().map_err(lost)?;
        let played = (shared.play)(base, game, &mut |row: &[u8]| {
            shared.go_on()?;
            put(&mut pipe, "ledger", row).map_err(lost)
        })?;
        if let Some(stop) = &played.stop {
            put(&mut pipe, "stop", &canonical(stop)).map_err(lost)?;
        }
        put(&mut pipe, "game", &canonical(&played.game)).map_err(lost)?;
        pipe.flush().map_err(lost)?;
    }
    Ok(())
}

/// Plays the games of a permit that passed its start checks. The finished
/// folder holds no row.
pub(super) fn play_all(program: &Program<'_>, started: Started) -> Result<(), String> {
    let (mut folder, workers, games) = started.into_parts();
    let crew = program
        .pipes
        .take()
        .into_iter()
        .map(|pipe| Ok((program.base.fork_for_collection_v3()?, pipe)))
        .collect::<Result<Vec<_>, String>>()?;
    let shared = Shared::new(program.play, &games);
    let (_, elapsed_ns) = shared.with_crew(crew, |(base, pipe)| {
        // The text of a panic could name a card, and this error is printed.
        catch_unwind(AssertUnwindSafe(|| work(&shared, &base, pipe)))
            .unwrap_or_else(|_| Err("a panic outside a game".to_owned()))
    })?;
    folder.write_timing(elapsed_ns, games.len(), workers)?;
    folder.read_back()?;
    folder.finish()
}

mod tests {
    use super::super::rehearsal::{names_in, program, unchanged, Case, Kit, SAMPLE_DEAL};
    use super::*;
    use std::ffi::OsStr;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Mutex};

    /// What a finished run leaves. None of these files holds a row.
    const FINISHED: [&str; 4] = [
        "finished.json",
        "start_checks.json",
        "started.json",
        "timing.json",
    ];

    /// The other end of a pipe: all that has come through so far.
    #[derive(Clone, Default)]
    struct End(Arc<Mutex<Vec<u8>>>);

    impl End {
        fn bytes(&self) -> Vec<u8> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Write for End {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Plays the kit's deal as a rehearsal of a crash check, with one worker for
    /// each pipe.
    fn run(
        base: &FrozenPlayPolicyV1,
        kit: &mut Kit,
        pipes: Vec<Pipe>,
        play: &Play<'_>,
    ) -> (Case, Result<(), String>) {
        kit.deal["purpose"] = json!("crash_check_rehearsal");
        kit.permit["workers"] = json!(pipes.len());
        let case = kit.write(&unchanged);
        let program = program(base, play);
        *program.pipes.borrow_mut() = pipes;
        let result = execute(&program, &case.permit, &case.sha256);
        (case, result)
    }

    /// The games that a worker began, in its order.
    fn begun(bytes: &[u8]) -> Vec<u64> {
        bytes
            .split(|byte| *byte == b'\n')
            .filter_map(|line| line.strip_prefix(b"begin "))
            .map(|index| std::str::from_utf8(index).unwrap().parse().unwrap())
            .collect()
    }

    /// The same deal once as a survey plays it, with its rows in files, and then
    /// as a crash check.
    #[test]
    fn issue1342_survey_crash_check_hands_over_the_rows_of_a_survey() {
        let base = flat_v9_policy();
        let (first, count, limits) = SAMPLE_DEAL;
        let mut kit = Kit::playable(&base, first, count, limits).with_fitting_rules();
        let survey = kit.write(&unchanged);
        let program = program(&base, &play::play_game);
        execute(&program, &survey.permit, &survey.sha256).unwrap();
        let file = |name: &str| fs::read(survey.run.join(name)).unwrap();
        assert!(!file("stops.jsonl").is_empty());
        // What a worker says about one game, made from the files.
        let due = |index: u64| {
            let mut lines = format!("begin {index}\n").into_bytes();
            for (word, name) in [
                ("ledger ", "ledger.jsonl"),
                ("stop ", "stops.jsonl"),
                ("game ", "games.jsonl"),
            ] {
                for row in file(name).split(|byte| *byte == b'\n') {
                    let value: Value = serde_json::from_slice(row).unwrap();
                    if value["index"] == index {
                        lines.extend([word.as_bytes(), row, b"\n"].concat());
                    }
                }
            }
            lines
        };
        for workers in [1, 4] {
            // Clones of one end would be the same end.
            let ends: Vec<End> = (0..workers).map(|_| End::default()).collect();
            let pipes = ends.iter().map(|end| Box::new(end.clone()) as Pipe);
            let (case, result) = run(&base, &mut kit, pipes.collect(), &play::play_game);
            result.unwrap();
            assert_eq!(names_in(&case.run), FINISHED);
            let checks = fs::read(case.run.join("start_checks.json")).unwrap();
            assert!(checks == file("start_checks.json"));
            let mut played = Vec::new();
            for end in ends {
                let own = begun(&end.bytes());
                assert!(own.is_sorted(), "{own:?}");
                let lines: Vec<u8> = own.iter().flat_map(|index| due(*index)).collect();
                assert!(end.bytes() == lines, "{own:?} with {workers} workers");
                played.extend(own);
            }
            played.sort();
            assert!(played.into_iter().eq(0..count));
        }
    }

    /// A program that dies says nothing more. So the line for a game is out
    /// before the game begins, and all its rows are before the next one does.
    #[test]
    fn issue1342_survey_crash_check_keeps_no_line_back() {
        let base = flat_v9_policy();
        let mut kit = Kit::made_up(&base, 1000, 3);
        let end = End::default();
        let play = |_: &FrozenPlayPolicyV1,
                    game: &Game,
                    sink: &mut LedgerSink<'_>|
         -> Result<Played, String> {
            let index = game.index;
            let earlier = "begin 0\nledger {}\nstop {\"a\":1}\ngame {}\nbegin 1\nledger {}\n\
                           stop {\"a\":1}\ngame {}\nbegin 2\n";
            let end = String::from_utf8(end.bytes()).unwrap();
            assert!(earlier.starts_with(&end), "{end}");
            assert!(end.ends_with(&format!("begin {index}\n")), "{end}");
            sink(b"{}")?;
            Ok(Played {
                game: json!({}),
                stop: Some(json!({"a": 1})),
            })
        };
        let (case, result) = run(&base, &mut kit, vec![Box::new(end.clone())], &play);
        result.unwrap();
        assert_eq!(names_in(&case.run), FINISHED);
        assert_eq!(begun(&end.bytes()), [0, 1, 2]);
    }

    /// Without its start script the program ends. And no error text holds that of
    /// a panic, because it could name a card.
    #[test]
    fn issue1342_survey_crash_check_ends_when_nobody_listens() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("nobody listens"))
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        fn panics(
            _: &FrozenPlayPolicyV1,
            _: &Game,
            _: &mut LedgerSink<'_>,
        ) -> Result<Played, String> {
            panic!("the name of a card")
        }
        let base = flat_v9_policy();
        let mut kit = Kit::made_up(&base, 1000, 3);
        let cases: [(Pipe, &str); 2] = [
            (
                Box::new(Closed),
                "worker 0: a row could not be handed over: nobody listens",
            ),
            (Box::new(End::default()), "worker 0: a panic outside a game"),
        ];
        for (pipe, says) in cases {
            let (case, result) = run(&base, &mut kit, vec![pipe], &panics);
            assert_eq!(result.unwrap_err(), says);
            let left = ["start_checks.json", "started.json"];
            assert_eq!(names_in(&case.run), left);
        }
    }

    /// The real entry with one short game, started as the script starts it.
    #[test]
    fn issue1342_survey_crash_check_starts_only_with_a_pipe() {
        let base = flat_v9_policy();
        let mut kit = Kit::made_up(&base, 1000, 1);
        kit.deal["purpose"] = json!("crash_check_rehearsal");
        let case = kit.write(&unchanged);
        let here = module_path!().split_once("::").unwrap().1;
        let parent = here.strip_suffix("crash_check::tests").unwrap();
        let start = |pipes: Option<&OsStr>, stdin: Stdio| {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .arg(format!("{parent}run::cube_survey_v2_run"))
                .args(["--exact", "--ignored", "--nocapture"])
                .env("CUBE_SURVEY_V2_PERMIT", &case.permit)
                .env("CUBE_SURVEY_V2_PERMIT_SHA256", &case.sha256)
                .env_remove(PIPES)
                .envs(pipes.map(|pipes| (PIPES, pipes)))
                .stdin(stdin);
            let done = command.output().unwrap();
            let said = [done.stdout, done.stderr].concat();
            (done.status.code(), String::from_utf8(said).unwrap())
        };

        // Not from the script. As in a survey, this is a panic.
        let (code, said) = start(None, Stdio::null());
        assert_eq!(code, Some(101), "{said}");
        let says = "a crash check needs its start script, ";
        assert!(said.contains(says), "{said}");

        // A file, the null device, and one pipe for two workers. Only Linux names
        // an open pipe by a path. Here it is the program's input.
        let rows = case.folder.join("rows");
        fs::write(&rows, b"").unwrap();
        let mut wrong = vec![rows.as_os_str()];
        if cfg!(target_os = "linux") {
            wrong.extend(["/dev/null", "/dev/fd/0:/dev/fd/0"].map(OsStr::new));
        }
        for paths in wrong {
            let (_end, pipe) = io::pipe().unwrap();
            let (code, said) = start(Some(paths), pipe.into());
            assert_eq!(code, Some(1), "{paths:?}: {said}");
            let says = "cube-crash-check: a crash check hands its rows only to pipes, \
                        and each worker has its own\n";
            assert!(said.contains(says) && !said.contains("panicked"), "{said}");
            assert!(!case.run.exists(), "{paths:?}");
        }
        assert_eq!(fs::read(&rows).unwrap(), b"");

        if cfg!(target_os = "linux") {
            let (end, pipe) = io::pipe().unwrap();
            let end = std::thread::spawn(move || io::read_to_string(end).unwrap());
            let (code, said) = start(Some(OsStr::new("/dev/fd/0")), pipe.into());
            assert_eq!(code, Some(0), "{said}");
            let lines = end.join().unwrap();
            assert_eq!(begun(lines.as_bytes()), [0]);
            assert!(lines.lines().last().unwrap().starts_with("game {"));
            assert!(lines.ends_with('\n'));
            assert_eq!(names_in(&case.run), FINISHED);
        }
    }
}
