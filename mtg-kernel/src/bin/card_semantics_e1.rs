//! Offline checkpoint export and paired fork import. Takes one JSON request path.
fn main() {
    // Attach and export load the same large native training state as the
    // checkpoint converter, including both optimizer moment arrays.
    let result = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(run)
        .map_err(|error| error.to_string())
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| "card semantics worker panicked".to_owned())?
        });
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: card_semantics_e1 REQUEST.json")?;
    if args.next().is_some() {
        return Err("usage: card_semantics_e1 REQUEST.json".into());
    }
    let request = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let result = mtg_kernel::expanded_deck_training_v1::card_semantics_tool_json_v1(&request)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    Ok(())
}
