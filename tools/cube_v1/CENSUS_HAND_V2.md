# By-name hand knowledge in the dealt census

The `cube_b_census_v1` example has a separate `--mode dealt-v2` for engineering checks on pairs. It requires two externally supplied SHA-256 values. It never selects a mode by looking inside the schedule. This route produces unsigned evidence with `qualification: false`. It cannot supply a historical baseline or authorize a run.

## Bind the files

1. Keep the exact standalone `cube_deal_schedule/v1` file from `deal.py`, including the final LF. Record its digest independently. Use 40-card pairs, starter 0 and the physical and policy caps of 16,384 and 32,768. Keep the original pool, constants, namespace, run and half-open update range.
2. Call `tools.cube_v1.census_hand_v2.materialize` with the pool and constants **bytes**, the same keys and the recorded `dealer_sha256`. It regenerates the dealer output before adding the profile. Preserve its returned UTF-8 bytes unchanged and pin their digest separately.
3. Supply the stamped file as `--schedule`, its digest as `--schedule-sha256` and the original digest as `--dealer-sha256`. The supervisor and each worker check the file they actually read. They reconstruct both serializations, verify every game before slicing and keep the original order. Index is the absolute file position. Iteration is the dealer update, including a nonzero starting offset. Game is the slot within that update.

The stamped schema is `cube_deal_schedule/v2`. Require `cube_hand_profile="cube-hand/v2"` and Boolean `hand_knowledge_by_name_v2=true` on the schedule, and the same Boolean on each episode. No runtime override, sideboard, opening, alternate schema, positional encoding, duplicate field or extra key is accepted. Standalone Read B and drafted pods keep their own formats.

## Know the opening

Every game of this mode opens like a game of the trainer. Both hands are dealt and both players finish their mulligans before turn one, so no opening card counts as drawn in turn one, and a library search lists its cards in the trainer's order. This is version 7 of the JSON interface, described under [London handoff (schema 7)](../../docs/design/limited_custom_session_v1.md#london-handoff-schema-7). The run record and each game row name it: `admission.opening` is `london-handoff/v1`.

The older names `cube_b_census_run/v2` and `cube_b_census_game/v2` have no such field. In those games the opening cards counted as drawn in turn one. This mode does not write the older names any more. Client matches, pilots and the older census modes keep the older opening.

## Interpret the evidence

- Admission names the requested profile, both pins and the actual caps. An admitted worker records its slot before play. A heartbeat or a cursor cannot establish a completed reset.
- A worker records `applied` only after observing by-name knowledge and the new opening enabled and the legacy departure rule disabled before and after the initial advance. A work bound during the opening deal leaves the world untouched and records `opening_work_bound`. A reset that fails to establish the rule records `unconfirmed`. Retain either failure for diagnosis and withhold the combined output.
- Each `cube_b_census_game/v3` row records the admission, worker check and reset status separately. The supervisor requires a confirmed application and checks the slot, decks, both seeds, seats and terminal classification. It compares the part bytes against the worker's final digest before creating the combined output and `cube_b_census_run/v3` record.
- A failed worker stops this mode. Keep the parts, progress files and stderr. A verified prefix and a matching next-slot cursor can identify a lost game. Its reset status is `unknown`. An ambiguous exit or stale cursor carries no substitute game. There is no trim, respawn or in-run replay.
- Use an exclusive directory and retain independent custody of the inputs, binary, outputs and process logs. The part digest detects edits to a part alone. It cannot authenticate a replacement of both the part and its cursor. Treat a nonzero process exit, a missing file or a partial publication as incomplete.

The byte fixtures in `tests/fixtures/census_hand_pair_v{1,2}.json` contain invented registry IDs. Python generates them with the existing dealer. The Rust example tests substitute the compiled registry in both projections. The fixtures exercise serialization and binding only.
