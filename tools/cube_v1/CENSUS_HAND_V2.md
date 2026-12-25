# By-name hand knowledge in the dealt census

The `cube_b_census_v1` example has a separate `--mode dealt-v2` for pairs. It requires two externally supplied SHA-256 values. It never selects a mode by looking inside the schedule. Without a signed file it produces unsigned evidence with `qualification: false`, for engineering checks only. A signed file can admit a run, see [below](#admit-a-run-with-a-signed-file). This route can never supply a historical baseline.

## Bind the files

1. Keep the exact standalone `cube_deal_schedule/v1` file from `deal.py`, including the final LF. Record its digest independently. Use 40-card pairs, starter 0 and the physical and policy caps of 16,384 and 32,768. Keep the original pool, constants, namespace, run and half-open update range.
2. Call `tools.cube_v1.census_hand_v2.materialize` with the pool and constants **bytes**, the same keys and the recorded `dealer_sha256`. It regenerates the dealer output before adding the profile. Preserve its returned UTF-8 bytes unchanged and pin their digest separately.
3. Supply the stamped file as `--schedule`, its digest as `--schedule-sha256` and the original digest as `--dealer-sha256`. The supervisor and each worker check the file they actually read. They reconstruct both serializations, verify every game before slicing and keep the original order. Index is the absolute file position. Iteration is the dealer update, including a nonzero starting offset. Game is the slot within that update.

The stamped schema is `cube_deal_schedule/v2`. Require `cube_hand_profile="cube-hand/v2"` and Boolean `hand_knowledge_by_name_v2=true` on the schedule, and the same Boolean on each episode. No runtime override, sideboard, opening, alternate schema, positional encoding, duplicate field or extra key is accepted. Standalone Read B and drafted pods keep their own formats.

## Know the opening

Every game of this mode opens like a game of the trainer. Both hands are dealt and both players finish their mulligans before turn one, so no opening card counts as drawn in turn one, and a library search lists its cards in the trainer's order. This is version 7 of the JSON interface, described under [London handoff (schema 7)](../../docs/design/limited_custom_session_v1.md#london-handoff-schema-7). The run record and each game row name it: `admission.opening` is `london-handoff/v1`.

The older names `cube_b_census_run/v2` and `cube_b_census_game/v2` have no such field. In those games the opening cards counted as drawn in turn one. This mode does not write the older names any more. Client matches, pilots and the older census modes keep the older opening.

## Admit a run with a signed file

Two options name the file. They belong together, and only this mode knows them:

    --authorization FILE --authorization-sha256 DIGEST

The digest comes from the caller, because a file can't vouch for itself. The supervisor and every worker read the file once, compare the digest and then compare each value of `program` with the run. The first difference ends the program with an error. A file that is wrong in any way never counts as "no file". With a signed file `--allow-non-a2-caps` is refused.

The file is a page for people with exactly one form for programs. The form stands between a line that is only `` ```json `` and the next line that is only `` ``` ``. The file is UTF-8 with LF line ends and has at most 65,536 bytes. This example has invented values:

```json
{
  "schema": "census-authorization/v1",
  "scope": "confirming-census",
  "program": {
    "namespace": "invented", "run": "one", "update_start": 0, "update_end": 2,
    "blocks": [[0, 120], [120, 240]], "parts": [],
    "cube_hand_profile": "cube-hand/v2", "hand_knowledge_by_name_v2": true,
    "hand_profile_sha256": "78e89d96791381c9b0737e6824f32e3533d1fa28b1f3b58cc1ff4432aa969296",
    "hand_decision_sha256": "2a4a106db58e0672e7f3bb8ccfb13bee3603f76a0fe9672c34ef7b197d24daf9",
    "opening": "london-handoff/v1",
    "run_record": "cube_b_census_run/v3", "game_record": "cube_b_census_game/v3",
    "max_driver_decisions": 16384, "max_physical_decisions": 16384,
    "max_policy_steps": 32768, "max_stack_objects": 128,
    "liveness": "per-decision-v1", "watchdog_seconds": 600,
    "git_commit": "1111111111111111111111111111111111111111",
    "git_tree": "2222222222222222222222222222222222222222",
    "executable_sha256": "3333333333333333333333333333333333333333333333333333333333333333",
    "card_db_hash": "0123456789abcdef",
    "pool_sha256": "4444444444444444444444444444444444444444444444444444444444444444",
    "constants_sha256": "5555555555555555555555555555555555555555555555555555555555555555",
    "dealer_sha256": "6666666666666666666666666666666666666666666666666666666666666666",
    "schedule_sha256": "7777777777777777777777777777777777777777777777777777777777777777"
  },
  "starter": {"workers": 12}
}
```

- **`scope`** is `confirming-census`, `byte-check`, `rehearsal-confirming-census` or `rehearsal-byte-check`. Only the first gives `qualification: true`. A byte check compares two computers, and a rehearsal tries out a signed run. They go the same way, and their games never count. A rehearsal needs a `namespace` that begins with `rehearsal-`, and the other two scopes refuse such a name. So a rehearsal can't use the name of a real run, and a real run takes no row, cursor or part from a rehearsal.
- **`program`** has exactly these names, each once. The program finds every value itself. For its own part it needs a clean source, and it takes the SHA-256 of its running file. `blocks` and `parts` are the exception, because only the file divides the games.
- **`blocks`** divides the whole schedule. The first block begins at game 0, each next one where the last one ended, and the last one ends with the schedule. The end of a range isn't part of it. A run is exactly one entry of this list.
- **`parts`** is empty at first. After a confirmed hang a new signed file lists what is left of that block, in rising order. Then a run can also be exactly one entry of `parts`. Any other range is refused, also one inside a block.
- **`starter`** is for the scripts that start the run. It has to be an object without a double name at any depth. Nothing else in it is checked here, and the run record repeats it as `starter_not_checked_here`.

`admission` in the run record and in every game row names the file's digest as `authorization_sha256`, its scope as `authorization_scope`, and the result as `qualification`. The run record also has `signed_range`, `watchdog_seconds` and `binary.executable_sha256`. `signed_range` names the entry that is the run, its list, and the block that holds it.

`--check-only true` makes every check of a real start, prints the run record and plays nothing. It works with and without a signed file.

## Follow a run

This mode writes two kinds of lines to standard error, each a JSON object of its own. Other messages can stand between them. The records don't depend on them, and a run goes on if nobody can read them.

    {"ended_by_program":false,"event":"worker_ended","games":[120,180],"process":4711,"status":"Exit(0)","worker":0}
    {"decisions":187,"event":"standstill","game":143,"idle_ms":600512,"worker":0}

- **`worker_ended`** comes once for every worker that was started. `games` is its whole range, `process` its process number. `status` is `Exit(0)` after a good end, otherwise `Exit(N)` with another number or `Signal(N)`. `ended_by_program` is `true` if the supervisor ended it because the run stopped.
- **`standstill`** comes for every game that made no progress for longer than the watchdog's time. It is written before the supervisor ends the workers. `idle_ms` is the measured time, and `decisions` is the count in the game's last heartbeat. The message that begins with `hang:` still follows and names one of these games.

`status`, `game` and `decisions` are `null` if the program can't know them. `game` and `games` count like the index in the rows.

## Interpret the evidence

- Admission names the requested profile, both pins and the actual caps. An admitted worker records its slot before play. A heartbeat or a cursor cannot establish a completed reset.
- A worker records `applied` only after observing by-name knowledge and the new opening enabled and the legacy departure rule disabled before and after the initial advance. A work bound during the opening deal leaves the world untouched and records `opening_work_bound`. A reset that fails to establish the rule records `unconfirmed`. Retain either failure for diagnosis and withhold the combined output.
- Each `cube_b_census_game/v3` row records the admission, worker check and reset status separately. The supervisor requires a confirmed application and checks the slot, decks, both seeds, seats and terminal classification. It compares the part bytes against the worker's final digest before creating the combined output and `cube_b_census_run/v3` record.
- A failed worker stops this mode, with a signed file too. Keep the parts, progress files and stderr. A verified prefix and a matching next-slot cursor can identify a lost game. Its reset status is `unknown`. An ambiguous exit or stale cursor carries no substitute game. There is no trim, respawn or in-run replay.
- Use an exclusive directory and retain independent custody of the inputs, binary, outputs and process logs. The part digest detects edits to a part alone. It cannot authenticate a replacement of both the part and its cursor. Treat a nonzero process exit, a missing file or a partial publication as incomplete.

The byte fixtures in `tests/fixtures/census_hand_pair_v{1,2}.json` contain invented registry IDs. Python generates them with the existing dealer. The Rust example tests substitute the compiled registry in both projections. The fixtures exercise serialization and binding only.
