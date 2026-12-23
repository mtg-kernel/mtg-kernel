//! Plays one development read of the Cube training (issue #1342, M3): a
//! finished checkpoint against one opponent, over the games of a pinned
//! request. The one argument is a folder that belongs to this start.
//! `expanded_deck_training_v1::cube_m3_panel_v1` says what goes into it, and
//! `m3_supervision_v1` which files and exit codes come out.
#![recursion_limit = "512"]

#[cfg(feature = "eternal-fixtures")]
mtg_kernel::fast_global_allocator!();

#[cfg(feature = "eternal-fixtures")]
fn main() -> std::process::ExitCode {
    use mtg_kernel::expanded_deck_training_v1::cube_m3_panel_v1::play_read_v1;
    use std::path::Path;
    use std::process::ExitCode;

    let mut arguments = std::env::args_os().skip(1);
    let (Some(folder), None) = (arguments.next(), arguments.next()) else {
        eprintln!("usage: cube_m3_panel_v1 FOLDER");
        return ExitCode::from(2);
    };
    // Copies of a model need more room than a small main thread has.
    let played = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || play_read_v1(Path::new(&folder)))
        .map(std::thread::JoinHandle::join);
    match played {
        Ok(Ok(Ok(()))) => ExitCode::SUCCESS,
        Ok(Ok(Err(error))) => {
            eprintln!("cube_m3_panel_v1: {error}");
            ExitCode::FAILURE
        }
        // Like a panic on the main thread.
        Ok(Err(_)) => ExitCode::from(101),
        Err(error) => {
            eprintln!("cube_m3_panel_v1: no thread: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(feature = "eternal-fixtures"))]
fn main() {
    eprintln!("cube_m3_panel_v1 needs the feature eternal-fixtures");
    std::process::exit(2);
}
