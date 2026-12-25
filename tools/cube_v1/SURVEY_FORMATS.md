# Cube survey file formats, version 1

This text fixes every file that three separate tools exchange:

- **The program** plays Cube games in which both seats choose at random among the offered actions. It records every choice, and every game that stops early. It is Rust test code.
- **The reader** decides what a finished run shows. It is `survey_reader.py`.
- **The rebuild** makes the card pool and the decks again from the rules below, so the program's own pool and decks can be compared with them. It is `survey_rebuild.py`.

They share only this text and the samples in section 11. Nobody copies or translates code from one into another. The two Python tools may share one helper module, `survey_common.py`.

If a sample disagrees with this text, or a sentence can be read in two ways, report it and use the stricter reading until it is settled. Every change to this text goes to the authors of all three tools.

## 1. Rules for every file

**Canonical JSON.** Every file written by these tools is canonical JSON. So is every input file in sections 2.2 to 2.6.

- UTF-8 without a byte order mark. No spaces or line breaks outside strings. No line break at the end.
- The keys of every object, at every level, in ascending code point order. Arrays keep their order.
- Characters are literal. Only `"`, `\` and U+0000 to U+001F are escaped, as `\"`, `\\`, `\b`, `\t`, `\n`, `\f`, `\r`, and lower-case `\u00xx` for the rest.
- Numbers are plain integers without a fraction, exponent, plus sign, leading zero or `-0`. They run from 0 to 2^64 - 1. Only numbers inside `menu`, `shown`, `semantic`, `pairs` and `reward` may be negative, down to -2^63.

In Python: `json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False).encode("utf-8")`. In Rust: `serde_json::to_vec(&serde_json::to_value(value)?)`.

**JSON Lines.** A `.jsonl` file has one canonical row per line, one byte 0x0A between two rows and none at the end. No rows means an empty file. Split it on the byte 0x0A only.

**Reading.** Parse the file, check that each object has exactly the keys given here, write it again in canonical form and compare the bytes. Refuse unknown, missing and repeated keys, and a wrong type. A Boolean is not a number. The objects inside `menu`, `shown` and `semantic` are the exception: their keys are the kernel's own. Refuse a repeated key there, but accept any key.

**Names.** A card name is the exact text in the card list. Never trim it, change its case, normalize it or replace it with an alias. "Ascending" for names means code point order.

**Digests.** SHA-256 of a file's exact bytes, as 64 lower-case hexadecimal digits.

**Schema.** Where a heading or a file name below gives a schema, the object has the key `schema` with exactly that text. The tables do not repeat it.

**File references.** `{"path", "sha256"}`. The path is relative to the folder of the file that contains it, with `/` between parts. It has no empty, `.` or `..` part, no backslash and no colon, and it does not start with `/`.

Below, "or null" marks the only values that may be null.

## 2. Inputs

### 2.1 Existing files

Other tools make these. They may have any JSON layout and extra keys, and only their digest binds them. Refuse a repeated key.

| File | What is used |
|---|---|
| Card list, `cube_list/v1` | `schema`, and `cards`: `{name, group}` in list order. No name twice, and none of the five basic land names |
| Gaps, `cube_coverage_gaps/v1` | `schema`, and the name arrays `partial`, `fdn_only` and `missing`. Every name is on the list |
| Removals | A plain array of names. Each once, in list order, all on the list. It may be empty |
| Card IDs, `cube_card_ids/v1` | `schema`, `kernel_carddb_hash` (16 lower-case hexadecimal digits), and `cards`: `{name, card_id, is_land, has_definition}` for every list name in list order, then Plains, Island, Swamp, Mountain, Forest. `card_id` is 0 to 65,535, or null exactly when `has_definition` is false. No two names share a `card_id` that is not null |

The example `cube_card_ids_v1` makes the last file.

### 2.2 `deal.json`, schema `cube_survey_deal/v1`

One set of games and the files they come from.

| Key | Value |
|---|---|
| `purpose` | `rehearsal`, `survey`, `confirmation`, `crash_check` or `crash_check_rehearsal`. Section 6.1 describes the last two |
| `first`, `count` | The game numbers are `first` to `first + count - 1`. `count` is 1 to 100,000. Section 3 says which numbers are allowed |
| `max_physical_decisions`, `max_policy_steps` | The two decision limits, each at least 1. The stack limit is no field of the deal (section 2.4) |
| `cube_list`, `gaps`, `removals`, `card_ids` | File references |
| `reference_card_ids` | A file reference or null. A second card ID file. Every tool checks its digest and form, and only the rebuild uses its content |
| `approvals` | `{name, sha256}` rows, ascending by `name`, no name twice. Empty only in a rehearsal |

`index` always means the position in this set, from 0. `seed` always means the game number, `first + index`. **A rehearsal** is a `rehearsal` or a `crash_check_rehearsal`.

### 2.3 `pool.json`, schema `cube_survey_pool/v1`

| Key | Value |
|---|---|
| `kernel_carddb_hash` | From the card ID file |
| `rows` | `{name, id, colours, land}` for every card that is not omitted, in list order |
| `basics` | `{name, id}` for Plains, Island, Swamp, Mountain, Forest, in that order |
| `omitted` | `{name, reasons}` in list order. `reasons` lists all that apply, in this order: `gap`, `removal`, `multicolor` |

`gap` means the name is in any of the three gap arrays. `multicolor` means the group is Multicolor. `land` is `is_land` from the card ID file. `colours` depends only on the group:

| Group | Colours | Group | Colours | Group | Colours | Group | Colours |
|---|---|---|---|---|---|---|---|
| White | `W` | Colorless | empty text | Gruul | `RG` | Golgari | `BG` |
| Blue | `U` | Azorius | `WU` | Selesnya | `WG` | Boros | `WR` |
| Black | `B` | Dimir | `UB` | Orzhov | `WB` | Simic | `UG` |
| Red | `R` | Rakdos | `BR` | Izzet | `UR` | Multicolor | always omitted |
| Green | `G` | | | | | | |

Refuse the whole deal if a group is unknown, if a pool card or a basic has no ID, or if a basic is not a land.

### 2.4 `decks.jsonl`

One row per game, in index order. For seed `N`, with `N` written as 16 lower-case hexadecimal digits in names:

```
{"profile": "cube-hand/v2", "index": I, "episode": {
  "id": "cube-census-<N>", "seed": N, "starting_player": N mod 2, "learner_seat": 0,
  "registered": [deck 0, deck 1], "selected": [deck 0, deck 1], "postboard": false,
  "max_physical_decisions": ..., "max_policy_steps": ..., "max_stack_objects": 128,
  "opening": "london-v1", "mulligan_modes": ["learned", "learned"],
  "deck_format": "limited40-v1", "priority_windows": ["engine-windows-v1", "engine-windows-v1"],
  "cube_flat_action_contract": true, "flat_v9": true, "hand_knowledge_by_name_v2": true}}
```

A deck is `{"label": "cube-<N>-s<seat>-<pair>", "mainboard": [40 IDs in ascending order], "sideboard": []}`. `registered` and `selected` are equal. Section 4 says how to choose the cards.

The two decision limits come from the deal. `max_stack_objects` is always 128, the stack limit of our Cube training: the session halts a game before any decision with more objects on the stack.

### 2.5 `permit.json`, schema `cube_survey_permit/v1`

One run of the program.

| Key | Value |
|---|---|
| `deal`, `pool`, `decks`, `rules` | File references |
| `phase` | `screen`, `repeat` or `final` |
| `workers` | 1 to 64. Exactly 1 in a repeat |
| `source_commit` | 40 lower-case hexadecimal digits, or null in a rehearsal |
| `executable_sha256` | Digest of the program's executable file, or null in a rehearsal |
| `policy` | `{feature_contract_digest, parameters_sha256}`: the text and the digest that the kernel reports for the scoring policy |
| `approvals` | Rows by the same rules as in `deal.json`. They may differ from the deal's. The permit of a survey, confirmation or crash check has the rows below |
| `out_dir` | The run folder, as a path by the rules of section 1 |

A `screen` and a `final` play every game of the deal. A `repeat` plays only index 0. A confirmation is always `final`. A crash check is never a `repeat`. Every run has a permit and a run folder of its own.

**The hand profile.** The permit of a survey, confirmation or crash check names it with these rows. Other rows may stand beside them.

| `name` | `sha256` |
|---|---|
| `hand-option` | `40e6d22b0d1c535c75ad4f63cd630ba237ec8e3d4c07a1a82d4de3981c0a5588` |
| `hand-profile` | `78e89d96791381c9b0737e6824f32e3533d1fa28b1f3b58cc1ff4432aa969296` |
| `hand-profile-signature` | `2a4a106db58e0672e7f3bb8ccfb13bee3603f76a0fe9672c34ef7b197d24daf9` |

The first is the digest of the text `{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":true}`. The other two are digests of files that are not public. If a row is missing or has another digest, the program refuses the permit before it makes the run folder, and the reader refuses the run. A rehearsal may leave these rows out, but it cannot give one of them another digest.

The permit of a crash check also has the rows `crash-check-review`, `crash-check-rules` and `owner-answer`, with the digests of files that are not public. The program only checks that these rows are there. A rehearsal may leave them out.

### 2.6 Rules file, schema `cube_survey_rules/v1`

What a stopped game means, and how many runs and games there are. The reader applies it. The program reads it for one purpose: to refuse the runs that section 6 names. The permit binds its digest, so it is fixed before the run.

| Key | Value |
|---|---|
| `status` | `draft` or `signed` |
| `approval_sha256` | Null in a draft, else the digest of the signed text |
| `classes` | An object with one entry for every class in section 5.3 except `natural`. Each value is `stop` or `void`. `panic` and `broken_check` are always `void` |
| `name_fields` | One or more of `cards`, `last_applied`, `last_sourced`, in that order. These fields name the cards of a stopped game |
| `name_phases` | One or both of `screen`, `final`, in that order. Names are collected from these runs. Screens agree with each other, so one is enough |
| `screen_workers` | The worker counts to compare, each 1 to 64, ascending, no value twice, at least one |
| `repeats` | The number of repeat runs, 0 to 64 |
| `screen_count`, `final_count` | The number of games in each kind of deal, each 1 to 100,000 |

The repository ships one draft, `survey_rules_draft.json`. Its counts suit the rehearsal.

## 3. Which game numbers are allowed

Numbers from 2^63 up are kept for real runs. Everything made up uses lower numbers. The program, the reader and the rebuild each apply all of this before the first deck is made or read, to the whole range at once.

1. `first + count - 1` must not pass 2^64 - 1.
2. **`rehearsal`:** the whole range is below 2^63 and has no number of point 4. The card list is refused if more than half of its `(name, group)` rows are also rows of `data/cube_v1/mtgo_vintage_cube_20261007.json`. A made-up list may use real card names, because the program can only play cards it knows.
3. **Survey and confirmation:** the whole range is at or above 2^63, and it contains no known number.
4. **`crash_check`:** the whole range is inside 4851011574577496064 to 4851011574594273279. These 2^24 numbers belong to this purpose alone. The card list has exactly the `(name, group)` rows of the file in point 2, in any order.
5. **`crash_check_rehearsal`:** the range is as in point 2. The card list is refused if even one of its names is in that file, whatever its group.

These are the known numbers. Public tests already use them:

| Numbers | Count |
|---|---|
| 13888764959166300160 to 13888764959166300359 | 200 |
| 13888764959167348736 to 13888764959167348739 | 4 |
| 13888764959167348849 and 13888764959167348952 | 2 |
| 18446744073709551615 | 1 |

The lock prevents accidents. It is not security.

## 4. How the decks are made

**Random words.** All arithmetic is on 64-bit unsigned integers and wraps. A stream has one state, `s`. Each word is made like this:

```
s = s + 0x9E3779B97F4A7C15
z = s
z = (z xor (z >> 30)) * 0xBF58476D1CE4E5B9
z = (z xor (z >> 27)) * 0x94D049BB133111EB
word = z xor (z >> 31)
```

From state 1, the first three words are `0x910a2dec89025cc1`, `0xbeeb8da1658eec67` and `0xf893a2eefb32555e`. The state after `n` words is the starting state plus `n * 0x9E3779B97F4A7C15`.

**`below(n)`.** Let `limit = floor(2^64 / n) * n`, calculated exactly: it can be 2^64. Take words until one is less than `limit`. The result is that word modulo `n`.

**`shuffle(items)`.** For `i` from the last position down to 1, swap `items[i]` with `items[below(i + 1)]`.

**One game.** Start one stream at `seed xor 0x637562656465616c`. It serves both seats, and it is never restarted. Then for seat 0, and after that for seat 1:

1. Shuffle the ten pairs `WU, WB, WR, WG, UB, UR, UG, BR, BG, RG`.
2. For each pair in shuffled order, find the unused pool rows whose colours are all in the pair. A colourless row always fits. Keep two arrays in pool order, one of nonlands and one of lands. Take the first pair with at least 23 nonlands and 2 lands.
3. If no pair has enough, refuse the whole deal, not only this game.
4. Shuffle the whole nonland array, then the whole land array. Take the first 23 and the first 2, and mark them used for this game.
5. Count the chosen nonlands that contain each colour of the pair. If more of them contain the pair's second letter, that colour gets 8 basics and the first gets 7. Otherwise the first gets 8 and the second 7.
6. The mainboard is the 40 IDs in ascending order.

**Library order.** The kernel shuffles the two sorted mainboards itself, with a different rule. Start one stream at `seed` for both seats. For seat 0 and then seat 1, for `i` from 39 down to 1, swap `cards[i]` with `cards[word mod (i + 1)]`, one word each time. The first seven cards are the hand.

## 5. How a game is played

### 5.1 Streams

Each game has three streams of its own:

| Stream | Starting state |
|---|---|
| Uniform | `seed xor 0x756e69666f726d00` |
| Policy, seat 0 and seat 1 | The first and the second word of a stream started at `seed xor 0x50414952504f4c31` |

### 5.2 One decision

1. Read the open decision and its menu.
2. Score the position. The policy takes one word from the acting seat's stream and names its own choice. That choice is recorded and never played.
3. Take one word from the uniform stream. The drawn choice is that word modulo the menu's width.
4. Submit the drawn choice.
5. The choice is **confirmed** when the session has replied and every check after the step (section 5.4) has passed. Only then does it get a ledger row.

All steps apply to a menu with one action too. If scoring fails, no uniform word is taken. The policy's word may be used already in a `refusal_other`, but never in a `refusal_encoding`.

### 5.3 Classes and stages

Every game ends in exactly one class.

| Class | When | Stage |
|---|---|---|
| `natural` | A confirmed choice finished the game normally | no stop row |
| `terminal_limit` | After a confirmed choice the session ended the game at one of the two decision limits | `terminal` |
| `terminal_halted` | After a confirmed choice the session halted the game. At the stack limit the reason is `engine_halted:StackSizeCapExceeded:source:<id>` | `terminal` |
| `terminal_before_menu` | The session's first response was an ending of any kind | `terminal` |
| `refused_configuration` | The kernel refused the episode's configuration | `configure` |
| `refused_session` | The kernel refused the reset | `reset` |
| `refusal_encoding` | The policy returned its typed encoding error | `score` |
| `refusal_other` | Scoring failed in any other way, or a score or the value was not finite | `score` |
| `step_error` | The session returned an error for the submitted choice | `step` |
| `panic` | A panic | where it happened |
| `broken_check` | One of the program's own checks failed | `check` |

The stages are `configure`, `reset`, `menu`, `score`, `draw`, `step`, `terminal` and `check`. A stopped game never ends the run: the other games are still played. No game is played twice within a run. If a check of section 5.4 fails, the class is `broken_check`, even if another class would fit too.

### 5.4 What the program checks itself

- **After the reset:** the values in `opening` (section 7.4), and both counters are zero. If the first response is an ending, it meets every rule of section 7.1 for endings.
- **At each decision:** its numbers fit section 7.1, and the menu's length is its width and at least 1. `shown` is null, or it has as many actions as `menu` and differs from it. Scoring did not change the open decision. If scoring gave a result, it has one score per action, the policy's own choice is less than the width, and `pairs` has an even length. For every reference in `menu` and `shown` (section 7.5) there is an object with its `arena_id`. That object's `zone_change_count` is not lower than the reference's, and if the two are equal, the kernel has a name for the object's card. This is checked before a choice is drawn. Each stream moved by exactly the words that section 5.2 allows. `pregame_decisions` and `first_turn` fit all menus so far, this one included, by the rule in section 7.4.
- **After each step, before the choice is confirmed:** the counters. The session's current response is the reply it gave. An ending carries the same counters and meets every rule of section 7.1 for endings. `pregame_decisions` and `first_turn` fit the menus, where the submitted choice counts as the next ledger row. At a natural end both are set.
- **After a step error:** the counters, `pregame_decisions` and `first_turn` did not change. The session has no ending, or a `halted` one that meets the rules of section 7.1.

None of these checks comes after a confirmed `terminal` reply.

## 6. The run folder

The folder must not exist before the run. No file is ever overwritten.

| File | Written | Content |
|---|---|---|
| `started.json` | Before the first deck is made | What was started |
| `start_checks.json` | Before the first reset | The program's own pool, and the comparison |
| `games.jsonl` | At the end | One game row per index |
| `stops.jsonl` | At the end | One stop row for every game that is not `natural`, in index order |
| `ledger.jsonl` | At the end | One ledger row per confirmed choice, in index order and then step order |
| `timing.json` | At the end | Time and workers |
| `finished.json` | Last | Size and digest of the six files above |

While it plays, each worker writes its rows to its own file in a subfolder `parts`, so a crash keeps what was played. The program removes `parts` after it has written the ordered files and before it writes `finished.json`. A finished folder holds exactly these seven files.

`start_checks.json`, `games.jsonl`, `stops.jsonl` and `ledger.jsonl` depend only on the inputs. They hold no time, worker, host, path or permit value. Two runs of one deal with different worker counts give the same bytes.

**`started.json`**, schema `cube_survey_started/v1`: `permit_sha256`. `executable_sha256`, which the program measures itself, also in a rehearsal. `kernel_carddb_hash` of the build. `policy`, as measured. `inputs`, an object with the digests of `deal`, `pool`, `decks`, `rules`, `cube_list`, `gaps`, `removals`, `card_ids` and `reference_card_ids`. Only the last may be null.

**`start_checks.json`**, schema `cube_survey_start_checks/v1`: `pool`, the program's own pool: the whole object of section 2.3, with its `schema`. `pool_sha256` and `decks_sha256`, the digests of the pool and deck files it would write. `games`, the deal's `count`. `difference`, null or a text that names the first difference from the given files. If there is a difference, no game is played, no later file is written and the program fails.

**`timing.json`**, schema `cube_survey_timing/v1`: `elapsed_ns`, from just before the first worker starts to just after the last one ends. `games`, the number of games played. `workers`.

**`finished.json`**, schema `cube_survey_finished/v1`: `files`, rows of `{name, bytes, sha256}`, ascending by name.

**Beside the folder** the launcher writes two files. `<out_dir>.log` is the program's complete output, in any form. `<out_dir>.exit.json`, schema `cube_survey_exit/v1`, is canonical like every other file and has `permit_sha256`, `exit_code` (0 to 2^32 - 1) and `log_sha256`.

**Starting the program.** The real entry is the ignored test `cube_survey_v2_run`. It reads the permit's path from `CUBE_SURVEY_V2_PERMIT` and its digest from `CUBE_SURVEY_V2_PERMIT_SHA256`. Before it makes the run folder it checks the permit's digest, every other digest, every format, section 3, the policy, the card database hash of the build against the card ID file, that this build has the same name for every ID in that file and, if the permit names one, its own executable. Also before that, a survey, confirmation or crash check is refused if `CI` or `GITHUB_ACTIONS` is set, or if the `status` in the rules file is `draft`. Any run is refused if the deal's `count` is not the rules file's: `final_count` for a `final`, else `screen_count`. So are a `screen` whose worker count is not in `screen_workers` and a `repeat` if `repeats` is 0.

**Contents that differ.** Some values can have the right format and still differ from what the program works out itself: the null IDs and the land flags in the card ID file, the values in `pool.json`, and what the decks in `decks.jsonl` hold. After it has made the run folder, the program compares them in this order. It takes the card ID file row by row, each ID before its land flag. If it can deal every game, it names the first value that differs in `difference`. If no colour pair has enough cards for a seat, it refuses the deal, and the folder holds only `started.json`. If a pool card or a basic has no ID, or if a basic is not a land, it refuses the deal before it makes the folder (section 2.3). Everything else in a deck row is checked before the folder is made: it follows from the deal, and `registered` and `selected` must be equal.

### 6.1 The crash check

A `crash_check` plays games on the real card list before a survey, only to find errors of the program. It keeps nothing else: no ledger, no game row, no stop row of an ordinary stop, and not how many games stopped. A `crash_check_rehearsal` does the same with a made-up list. Both run only on Linux on x86-64, and only `crash_check.py` starts them.

**The program** checks, deals and plays as for a survey, but it writes no row into a file. A finished run folder holds `started.json`, `start_checks.json`, `timing.json` and `finished.json`, and there is never a subfolder `parts`. Each worker hands its rows to the script through a pipe of its own, in lines that end in 0x0A:

| Line | When |
|---|---|
| `begin INDEX` | Before the game begins. `INDEX` is a decimal number |
| `ledger ROW` | For each ledger row, in step order |
| `stop ROW` | If the game has a stop row |
| `game ROW` | Last |

`ROW` has the bytes that a survey writes into its files. The variable `MTG_CUBE_CRASH_CHECK` holds the paths of the pipes, joined like those in `PATH`. A crash check is refused if there is not one pipe for each worker, and any other run if there is a pipe at all. A file, a terminal or the null device is no pipe, and no pipe may stand for two workers. If a run with this variable fails, the program does not panic: its last line is `cube-crash-check: ` and the reason, and it exits with 1. If the given files differ from its own (section 6), this reason begins with `the given files differ: `, and the program ends before it writes `start_checks.json`.

**The script** has one process at the end of each pipe. This process keeps the rows of one game in memory and checks them with the reader's own functions: the rows of a game (section 8.1), against the deck row of the rebuild, and what makes a run void (section 8.2). Then it throws them away. In a crash check `refusal_encoding`, `terminal_halted` and `terminal_limit` are `stop` and all other classes are `void`, whatever the rules file says. The first line that does not fit is an error, and the process reads no further: an unknown line, a row outside a game, a second `begin` inside one, anything but the game row after a stop row, or a game that is not in the deal. If the program ends inside a game, that alone is no error. But if the stop row of this game is there, it is still checked for what makes a run void.

The script also reads all that the program prints, because in test builds the engine's own lines can name cards. The log keeps only the place of a panic, the message of an abort, the program's last line, and what the test harness prints before and after the test. The harness's line `test ... ok` is left out. It looks different if the engine printed something during a game, so it would show that a game stopped. Before the first game the script switches memory dumps off, and a small test crash shows that none is left. If the script ends, the program ends with it.

**What the script is built for:** errors of the program, and one event from outside at a time. Such an event is a STOP, a restart, a power failure, a full disk or a signal. The files of a round come from `prepare`, and only the script writes into the round's folder. Two independent events in the same moment are outside of this, and so are files that somebody changed by hand and recorded anew. One thing can still be lost: what the script had not written down yet when it or the machine was ended. An error that is written down counts, whatever ended the start. If the program had finished and the start still has no `end.json`, the next `run` checks the program's own files, unless this start has such damage on record already. The script works nothing else out later from such a start, because the repeat plays the same games and has to pass every check. Before a run is played again, a person names the cause why its start did not finish, and the receipt shows it.

**A round** has one deal for the comparison: 500 games, played as a `screen` with 1 worker and again with the round's worker count. Both must give the same digests, and the script compares them while the second run goes on. Then come the main deals of 2,500 games, each played once as a `final`. Let `B` be the first number of the crash check (section 3). In round `r` the comparison starts at `B + (r - 1) * 2^18`. The first main deal starts 2^17 numbers later, and each further one right after the one before it. The script starts at most 90,000 games in the rounds 1 to 8 together, at most 110,000 in round 9, and at most 110,000 in round 10. Every start counts in full, whatever became of it. A row of `PLAYS.jsonl` that nobody can read counts as 2,500 games.

Only one round is open at a time: while a round has no receipt, the script prepares and plays no other round in the same folder. Once round 10 is judged, the script prepares and plays nothing more of this purpose, whatever the result is. The same goes for round 9 if it passed, or if it was judged before all its runs were over. After a round 9 that failed and was played to its end, rounds from 1 to 8 and round 10 can still follow.

**The plan** of a round is written by hand, in any JSON layout. Schema `cube_survey_crash_plan/v1`:

| Key | Value |
|---|---|
| `purpose` | `crash_check` or `crash_check_rehearsal` |
| `round` | 1 to 10. Round 10 needs a failed round 9, and another commit and program than that one had |
| `machine` | The computer's name, as Python's `platform.node()` gives it |
| `workers` | 2 to 64 |
| `mains` | The number of new main deals. Together with `again` 1 to 16 in the rounds 1 to 8, and exactly 38 in the rounds 9 and 10 |
| `again` | The names of deals that failed in another round, each with the number of its first round in front, such as `r1-main-00`. They keep their numbers, so `rehearsal` has to be the same as in that round. Empty in the rounds 9 and 10 |
| `source_commit`, `executable_sha256`, `policy` | As in a permit, and never null |
| `inputs` | File references for `cube_list`, `gaps`, `removals`, `card_ids` and `reference_card_ids`. The last may be null. A path is relative to the plan's folder, or absolute |
| `approvals` | The three rows that only a crash check has (section 2.5). A rehearsal may have others or none |
| `approval_sha256` | For the rules file. Null in a rehearsal |
| `rehearsal` | Null in a crash check, because its sizes are fixed. Else `{first, screen_count, final_count, max_physical_decisions, max_policy_steps}`, where `first` stands for `B` |

For a `crash_check` the script knows the digests of the approvals, of `approval_sha256`, `cube_list`, `gaps` and `removals`. It refuses any others, and also a pool that does not have 506 cards.

**The files.** One folder holds all rounds. `RUN` is `compare-one`, `compare-all`, `main-00`, `main-01` and so on. A deal that is played again has the number of its first round in front, such as `r1-main-00`.

| File | Content |
|---|---|
| `PLAYS.jsonl` | One row for each start, written right before its folder: `{purpose, round, run, games, permit_sha256, utc}`. A run must have as many folders as rows. If only the newest folder is missing, the next `run` makes it, and that start broke off |
| `STOP` | Made by a person. The script looks for this file right before it starts the program, and then about ten times a second. When it finds the file, it ends the program if that still runs, and starts nothing more. A start can still begin in the moment in which somebody makes the file, and the next look ends it. A program that finishes by itself in the moment of that look has finished |
| `LOCK` | `prepare`, `run` and `judge` hold it while they work, so a second command is refused |
| `round-N/ROUND-N.json`, schema `cube_survey_crash_round/v1` | All that is fixed before the first game: from the plan `purpose`, `round`, `machine`, `workers`, `mains`, `again`, `source_commit`, `executable_sha256`, `approvals` and `rehearsal`, then `rules_sha256`, and `runs` with the numbers of each run and the digests of its deal and permit. The numbers follow from the plan's values. The script works them out again each time and refuses the file if they differ, or if a run does not fit its permit |
| `round-N/RUN.permit.json` | A permit. The files that it names are in the same folder |
| `round-N/RUN/` | The newest start of a run. Older ones are renamed `RUN.1`, `RUN.2` and so on |
| `round-N/RECEIPT-N.json`, schema `cube_survey_crash_receipt/v1` | The judgement. `result` is `passed`, `failed` or `unfinished`, and `errors` counts each code. `failed_rounds` has the rounds that had failed before. It names no game and no card |

Each start has these files beside `run`, `run.log` and `run.exit.json`:

| File | Content |
|---|---|
| `clean` | Empty, and there before the program starts. It means that no error was found so far. The script removes it before it writes the first error row. A start without it has an error, also if no row says which |
| `errors.jsonl` | One error row for each error, written as soon as it is found |
| `digests.jsonl` | Only for a finished run: `{index, games, sha256}`. If the script could not write `end.json`, the next `run` removes it |
| `end.json`, schema `cube_survey_crash_end/v1` | `end`: `finished` if the program wrote `finished.json` and its exit code was 0. `stop` if the script ended it because of a STOP, or did not start it any more. Else `broken_off`. `files`: the digest of each file of this start. `running`: the games that had begun and not ended, but none after `stop`. `seconds`, or null if no program was started or the script did not live to the end |
| `cause.json`, schema `cube_survey_crash_cause/v1` | `cause`: why a run did not finish, also after a STOP. A person gives this text to `run`. It is null if nobody knows, and that is an error. The script never decides it by itself |

A game's digest is over its game row or, if it stopped, over its game row and its stop row, joined by 0x0A. `digests.jsonl` has a row for each game of a `screen`. For a `final` it has one for every 500 games, over their digests as text, joined by 0x0A.

**An error row** is `{index, reasons, stop, nameless}`. `index` is null if the error belongs to no game. `reasons` has rows of `{code, detail}`. `stop` is the whole stop row if the game's class is `void`, else null. `nameless` is null, except after `cards_incomplete`: there it is the place and the `id` of the first reference without a name, if there is one. The codes are the reader's (section 8.3) and these:

| Code | Meaning |
|---|---|
| `check_failed` | The check of a game broke off, or a whole process that checks games did, or it said something that the script does not know. Of an exception `detail` has only the kind and the place in the tools |
| `missing`, `twice`, `foreign` | A run that wrote `finished.json` lacks a game, a game came twice, or a game is not in the deal |
| `unreadable` | The program handed over an unknown line or one in the wrong place, or the last line of a run that wrote `finished.json` is cut off |
| `digests_differ` | The two runs of the comparison have different digests for this game |
| `panicked` | The program's output has the words `panicked at`, also if the program caught the panic |
| `abort`, `crash` | The output has the message of an abort. A signal such as SIGSEGV ended the program |
| `difference` | The program's last line says that the given files differ |
| `standstill`, `too_long` | No game began or ended for 30 minutes, or the run took more than 3 hours. The script then ends the program and the checks |
| `damaged` | The files of a run that wrote `finished.json` do not fit its permit |
| `broken_off`, `not_written` | Only in the receipt. A run did not finish and nobody knows why. An error was found, but its row is not whole or not there |

## 7. The rows

### 7.1 Shared parts

**Counters:** `{policy_steps, physical_decisions}`, as the session reports them.

**Decision:** `{step, revision, physical_decision, substep, substeps, actor, kind, width}`. `actor` is `p0` or `p1`. `kind` is `surface`, `attacker_inclusion` or `blocker_inclusion`. `width` is the number of actions. `revision` always equals `step`. `substep` is less than `substeps`. Within one physical decision, `substep` starts at 0 and goes up by 1, and `substeps` stays the same. For every decision, `step` and `physical_decision` equal the two counters at that moment. A confirmed choice adds 1 to `policy_steps`. It adds 1 to `physical_decisions` only if `substep + 1` equals `substeps`.

**Choices:** `{drawn, submitted, confirmed}`. Each is an action index or null. A choice that was never made is null.

**Stream:** `{start, end, draws}`. `start` and `end` are states, and `draws` counts the words taken. The program reads `end` from the live stream and does not calculate it.

**Ending:** `{classification, outcome, code, winner, reward, reason}`. Only these combinations exist:

| `classification` | `outcome` | `code` | `winner` | `reward` | `reason` |
|---|---|---|---|---|---|
| `natural` | `p0_win` | `natural_game_over` | `p0` | `[1,-1]` | any other text |
| `natural` | `p1_win` | `natural_game_over` | `p1` | `[-1,1]` | any other text |
| `natural` | `draw` | `natural_game_over` | null | `[0,0]` | any other text |
| `truncated` | `truncated` | `decision_cap` | null | `[0,0]` | `physical_decision_cap_reached:N` or `policy_step_cap_reached:N`, with the deal's limit |
| `halted` | `halted` | `fail_closed` | null | `[0,0]` | starts with `engine_halted:` or `fail_closed:` |

"Any other text" does not start with `physical_decision_cap_reached:`, `policy_step_cap_reached:`, `engine_halted:` or `fail_closed:`.

The counters belong to these rules: at the physical decision limit, `physical_decisions` equals `N`. At the policy step limit, `policy_steps` is at most `N`: the session does not open a group of substeps that would pass it.

The class of a game decides which ending it has:

| Class | `ending` |
|---|---|
| `natural` | `natural` |
| `terminal_limit` | `truncated` |
| `terminal_halted` | `halted` |
| `terminal_before_menu` | any of the table |
| `step_error` | null, or `halted` if the error also ended the session |
| `panic`, `broken_check` | null, or whatever the session showed |
| the other four | null |

**Menu:** the session's actions in its own order. Each is the kernel's action object, with the tag `action_kind`. **`shown`** is the same menu in the form that the acting player's encoder sees, or null if that form is identical.

### 7.2 Ledger row

One row per confirmed choice.

| Key | Value |
|---|---|
| `index`, `decision`, `menu`, `shown` | As above |
| `pairs` | The policy's pairing input: an array of integers with an even length, possibly empty |
| `input_digest` | The policy's digest of its input, 64 lower-case hexadecimal digits |
| `logit_bits`, `value_bits` | The bits of each 32-bit score, one per action, and of the value, as integers |
| `policy_word`, `policy_choice` | The word from the acting seat's stream, and the policy's own choice |
| `uniform_word` | The word from the uniform stream |
| `choices` | All three are the same index |
| `source` | The card ID of the chosen action's source, or null. The source is the reference under the action's top-level key `source` |
| `reply` | `decision` or `terminal` |
| `after` | The counters after the reply |

### 7.3 Stop row

| Key | Value |
|---|---|
| `index`, `seed`, `class`, `stage` | |
| `error` | The exact error text, panic text, failed check or ending reason. Never null |
| `refusal_kind` | The encoding error's typed form as text for `refusal_encoding`, else null |
| `decision`, `menu`, `shown`, `input_digest` | Of the decision that this row describes (see below). Null if there is none, or if the value could not be read |
| `refs`, `cards`, `cards_complete` | Section 7.5 |
| `last_applied`, `last_sourced` | Section 7.6 |
| `choices` | For the described decision. All null if there is none |
| `counters`, `ending`, `streams` | The same values as in the game row |

**Which decision it describes.** For `terminal_limit` and `terminal_halted` it is the last confirmed decision, the one whose answer ended the game. Its values equal the last ledger row. For `terminal_before_menu`, `refused_configuration` and `refused_session` there is none. For every other class it is the open decision that was never confirmed. It has no ledger row. A `panic` or `broken_check` can also come before the first decision is open, and a `panic` also after a confirmed `terminal` reply. Then there is none.

### 7.4 Game row

| Key | Value |
|---|---|
| `index`, `seed`, `class` | |
| `counters` | `after` of the game's last ledger row, or two zeros if it has none. A choice that was not confirmed is never counted |
| `episode` | The episode ID |
| `starting_player` | 0 or 1, as in the decks row |
| `ending` | The session's ending, or null. Section 7.1 says which |
| `opening` | Null if the reset gave no session, or if a panic came before the program had read it. Else the object below |
| `streams` | `{uniform, policy}`. `policy` is an array of two streams, seat 0 and then seat 1 |
| `ledger_rows`, `ledger_sha256` | The number of this game's ledger rows, and the digest of those rows joined by 0x0A |

`opening` records what the live session showed. Required values are in brackets.

- `cube_actions` (true), `hand_knowledge_by_name_v2` (true), `hand_departures_by_name_v1` (false), `mulligan_modes` (`["learned","learned"]`)
- `library_sha256`: digest of the canonical JSON of `[[40 IDs], [40 IDs]]`, hand first and then library, right after the reset. It must match section 4.
- `pregame_decisions`: null while the opening is unfinished, else `[a, b]`, the numbers of decisions that seat 0 and seat 1 answered in it, each at least 1. Those are the game's first `a + b` ledger rows.
- `first_turn`: null while the opening is unfinished, else `p0` or `p1`, the player whose turn is first. It must be the starting player.

The menus show whether these two values are right. A menu belongs to the opening exactly if every action in it has the `action_kind` `choose_london_mulligan` or `choose_london_bottom`. With `[a, b]`, the menus of the first `a + b` ledger rows belong to the opening, and no later menu does. With null, every menu does. This includes the menu of a stopped game's open decision. Both values are null or neither is, and in a `natural` game neither is.

### 7.5 References to cards

A **reference** is any object inside an action that has exactly these six keys: `arena_id`, `card_db_id`, `owner`, `controller`, `zone`, `zone_change_count`. A card name that appears only as text, such as a chosen name, is not a reference. The menu still keeps it.

`refs` has one row for every reference in `menu`, and after those one for every reference in `shown` if it is not null. Within each they are ordered by action, and within an action in the order in which they start in the canonical text.

| Key | Value |
|---|---|
| `in` | `menu` or `shown` |
| `action` | The action's index |
| `role` | The path of keys and array positions from the action to the reference, joined by dots, such as `source`, `target.object` or `cost_targets.1` |
| `occurrence` | 0, 1, 2 and so on within this action of `menu`, and from 0 again within this action of `shown` |
| `id`, `arena_id`, `zone_change_count`, `zone`, `owner`, `controller` | From the reference. `id` is its `card_db_id` |
| `name` | The kernel's name for `id`, or null if it has none |
| `live_name` | If the object with this `arena_id` still has this `zone_change_count`: the kernel's name for that object's card. Null if its count is higher |

The program looks names up while the decision is open. `cards` is every `name` and `live_name` in `refs` that is not null, ascending, each once.

A null `live_name` is ordinary: the object has left since, such as a creature that died or a spell that resolved. The row keeps the null. It never stands for a failed lookup: no such object, a lower count or a card without a name is a `broken_check` (section 5.4). `live_name` is the name of the card, which can differ from the name the object shows, for example after it has transformed. If the card was a copy or face down when it left, `name` alone does not say which card it was.

`cards_complete` is true only if `menu` is not null and no `name` is null. A menu without references is complete, with an empty `cards`. A lookup that finds a higher count has not failed. If a lookup fails, keep what was found and set it to false. Only then may `refs` be shorter: it is the beginning of the full list. `cards_complete` may be false for a list that is whole, but never true for one that is not.

### 7.6 The last action

`last_applied` is the last confirmed choice of any kind. `last_sourced` is the last confirmed choice that had a source. A Pass has no source: it changes `last_applied` and leaves `last_sourced` alone. If the last confirmed choice had a source, both fields hold the same object. Each has one of these forms:

- `{"state": "none"}`: no such choice was confirmed.
- `{"state": "applied", "step", "action", "semantic", "source"}`: the choice's step, index, action object from `menu`, and source. `source` is null or `{id, name, live_name}`, read while that decision was open. Each of the two names may be null, as in section 7.5.
- `{"state": "unknown"}`: in a `panic` or `broken_check` whose described decision has a submitted choice. Nobody can say then whether it was applied. Both fields are unknown in every such game, and in no other.

A `step_error` did not apply the choice, so both fields describe the choices before it.

## 8. The reader

```
python -I -B tools/cube_v1/survey_reader.py MODE --out VERDICT --run PERMIT SHA256 [--run PERMIT SHA256 ...]
```

| Mode | Runs it needs |
|---|---|
| `screen` | One `screen` for each value in `screen_workers`, and `repeats` runs of `repeat` |
| `survey` | The same, and one `final` |
| `confirmation` | One `final` |

The given digest is the one that was recorded for the permit. `VERDICT` must not exist. A wrong command line, or an existing `VERDICT`, exits with code 2 and writes nothing. The reader reads the ledger line by line and never loads it whole. It refuses both purposes of a crash check in every mode, with `mismatch`.

### 8.1 What it checks

- **Files:** every rule of sections 1 to 4, for which it makes the pool and every deck row again, every digest, the exit record with exit code 0, the exact set of files in the run folder, and `difference` null.
- **Each run against its permit:** the digests in `started.json`, the measured executable if the permit names one, the measured policy, `kernel_carddb_hash` against the card ID file, the pool in `start_checks.json` and both of its digests, and `games` and `workers` in `timing.json`.
- **Runs together:** no two with the same permit digest. One purpose: `rehearsal`, or `confirmation` in that mode and `survey` in the other two. `draft` rules fit only a `rehearsal`. One rules file, policy, source commit, measured executable, card list, gap file, removal file, card ID file, pool and pair of decision limits. All screens and repeats use one deal. The final run uses another deal, and the two ranges do not overlap. The counts equal the rules file's counts.
- **Rows:** every played index once and in order, `seed`, `episode`, `starting_player` and `library_sha256` from the decks row, and `opening`.
- **Decisions:** steps from 0 without a gap, counters, every word and stream end, every drawn choice, `source`, `reply`, and the opening by actor and by menu (section 7.4). All score and value bits are finite 32-bit values. `policy_choice` only has to be less than `width`. `shown` is null, or it has as many actions as `menu` and differs from it.
- **Draws:** let `n` be the number of ledger rows. The uniform stream has `n` draws, or `n + 1` if a choice was drawn and not confirmed. Each policy stream has one draw per ledger row of its seat, and one more for the acting seat if the open decision was scored. In a `refusal_other` that one word may or may not be used.
- **Class:** `stage`, `ending`, `choices`, `counters` and the described decision fit the class. A game that ended because of a decision limit after a confirmed choice is `terminal_limit`. One that halted at the stack limit is `terminal_halted`, with the reason in section 5.3. No row holds the size of the stack, so the reader cannot check that limit itself. For the three `terminal` classes `error` equals the ending's reason. In a refusal by the policy all three choices are null. In a `step_error` only `confirmed` is null. The last ledger row's `reply` is `terminal` in a `natural`, `terminal_limit` or `terminal_halted` game, either of the two in a `panic`, and `decision` in every other class. In all earlier rows it is `decision`.
- **A panic or a failed check:** a `panic` or `broken_check` records what the program saw at that moment, and it always makes the run void. So only the types of these values are checked, and no other rule of this section applies to them: `opening` and `ending`; `decision`, `menu`, `shown`, `input_digest` and `choices.drawn` of its open decision; `end` and `draws` of its streams. `submitted` is null or equal to `drawn`, and `confirmed` is null. `refs`, `cards` and `cards_complete` still have to fit its menus.
- **Cards:** it rebuilds `refs`, `cards` and both last actions from the menus. `cards_complete` must be false if `menu` is null, if `refs` is not whole, or if it has a null `name`. A null `live_name` alone does not make it false. It may be false in any other case too. `name` must equal the card ID file's name for every ID that file has. For other IDs, and for `live_name`, only the type can be checked. In a `terminal_limit` or `terminal_halted` game the source of `last_applied` has the same `name` and `live_name` as the `source` reference of that action in `refs`, if `refs` holds it.
- **Screens and repeats:** all screens have the same bytes in the four files that depend only on the inputs. Each repeat has the same `start_checks.json`, and its rows equal the rows of index 0 in the screens.

### 8.2 The result

- **`refused`**: any check failed. Exit code 2.
- **`void`**: the evidence is sound, but a game's class is `void` in the rules, or a stopped game has `cards_complete` false, an `unknown` last action, or a last action whose source has a null `name`. A class without a menu always has `cards_complete` false, so it always makes the run void. Exit code 3.
- **`clean`**: neither. Exit code 0.

A run can have several reasons. List them all as far as the files can be read. A refusal is reported before a void.

**Width.** The chosen worker count is that of the screen with the smallest `elapsed_ns`. If two are equal, take the lower count. In `survey` mode the final run must have used it.

### 8.3 `cube_survey_verdict/v1`

| Key | Value |
|---|---|
| `mode`, `result` | |
| `purpose` | The runs' purpose, or null if it could not be read |
| `eligible` | True only if the result is `clean`, the rules are `signed` and the purpose is not `rehearsal`. In `confirmation` mode `zero_stops` must also be true |
| `rules` | `{sha256, status}` or null |
| `reasons` | `{run, code, detail}`. `run` is the position of the run on the command line, from 0, or null for a reason about several runs. All refusals come first, then all voids. Each group is ordered by `run`, with null last. `detail` is free text |
| `runs` | `{permit_sha256, phase, workers, games, classes}` in command line order. `classes` counts the games of every class, zeros included. A value that could not be read is null; the digest is always there |
| `width` | The chosen worker count. Null in `confirmation` mode, and when a run could not be read or the screens are not the ones that the rules ask for |
| `names` | In `survey` mode with a `clean` result, an object with one entry for each of `name_fields`, else null |
| `zero_stops` | In `confirmation` mode with a `clean` result, whether no game stopped, else null |

An entry in `names` is an array of `{name, on_list, games}`, ascending by name. `games` is the seeds of the stopped games that name the card in that field, ascending. `on_list` says whether the name is on the card list. For the two last-action fields, both `name` and `live_name` of the source count, a null `live_name` not.

Codes for a refusal: `digest`, `format`, `file_set`, `exit`, `lock`, `mismatch` (runs that do not belong together), `count`, `row_order`, `game`, `ledger`, `stream`, `class`, `cards`, `last_action`, `screen_differs`, `repeat_differs`, `width`. Codes for a void: `void_class`, `cards_incomplete` (also for a null `name` in a last action), `last_unknown`.

## 9. The rebuild

```
python -I -B tools/cube_v1/survey_rebuild.py DEAL SHA256 OUT_DIR [--earlier REPORT SHA256 ...]
```

It accepts every purpose of section 2.2. It checks sections 1 to 3, makes the pool and every deck, and writes `pool.json`, `decks.jsonl` and `rebuild.json` into `OUT_DIR`, which must not exist. If anything is refused it writes nothing, prints the reason and exits with code 2.

**`rebuild.json`**, schema `cube_survey_rebuild/v1`: `deal_sha256`, `pool_sha256`, `decks_sha256`, `games`. `reference_card_ids_sha256`, or null. `pairs`, one digest per game in index order. `earlier`, the digests of the earlier reports in the order given.

**Pair digest.** Put the 40 card names of each deck in ascending order. Put the two arrays in ascending order, compared name by name. The pair digest is the digest of the canonical JSON of that array of two arrays. Refuse the deal if two of its games have the same pair digest, or if one is in an earlier report.

**Second card ID file.** If the deal names one, it must cover the same names in the same order. Every pool row and basic must have an ID in it and the same `is_land`. Put the pool rows and basics in ascending order of their IDs: the names must come in the same order under both files. Then both builds would deal, sort and shuffle the same cards. Refuse the deal otherwise.

## 10. What stays outside

These files show what ran and what it recorded. They do not show who approved a run, whether it was the only one, or whether its numbers were seen before. That belongs to the custody record.

## 11. Samples

`tests/fixtures/survey_deal_v1/` holds one made-up deal of 8 games, 1000 to 1007. Its 115 card names and all IDs are invented, so the rebuild and the program's dealer can use it, but the program cannot play it.

| File | Content |
|---|---|
| `list.json`, `gaps.json`, `removals.json`, `ids.json` | Inputs of section 2.1. The IDs do not follow the list order |
| `deal.json` | The deal |
| `pool.json`, `decks.jsonl` | What the rebuild and the program must produce, byte for byte |
| `vectors.json` | Values for tests: words from state 1, the first three deal words of game 1000, and for each game the uniform and policy starting states, `library_sha256` and the pair digest |

A second sample, one complete rehearsal run of real cards on a made-up list, comes with the program.
