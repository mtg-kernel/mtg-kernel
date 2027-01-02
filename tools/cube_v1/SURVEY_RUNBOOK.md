# Running the Cube survey program

The order of steps from the deal file to the verdict. [SURVEY_FORMATS.md](SURVEY_FORMATS.md) fixes every file and what each tool checks.

**Real runs:** a survey or a confirmation needs a signed permit and a custody record first. The permit also names the hand profile (section 2.5 of the formats). This page does not cover them.

**One survey, one platform.** Make all runs of a survey on one machine, and do not update its system in between. The scores use the system's own `tanh`, so another processor type or system library can change their last bits. The reader compares the screens with each other, but nothing would show that the final run came from another platform.

**A rehearsal** has a made-up card list and low game numbers. Its verdict can be `clean`, but never `eligible`. Run the commands below in one Bash shell at the root of the repository, with Python 3.11 or newer. On Windows use Git Bash. Stop at the first command that fails.

1. Build the test binary. Cargo prints its path. `R` is a new folder, and its path has no spaces.

   ```bash
   cargo test --release --locked -p mtg-kernel --lib --features eternal-fixtures --no-run
   BINARY=target/release/deps/mtg_kernel-0123456789abcdef
   R=/tmp/cube-rehearsal
   ```

2. Write the files. `$R/screen` gets the deal for the screens and the repeats, and `$R/final` gets another deal for the final run. Each folder also has the inputs, the pool, the decks, the draft rules and its permits. `w4` is a run with 4 workers, and `r1` is the first repeat.

   ```bash
   CUBE_SURVEY_V2_REHEARSAL_DIR=$R "$BINARY" --exact --ignored \
     expanded_deck_training_v1::tests::field_coverage_probe_v1::cube_census_v1::survey_v2::rehearsal::cube_survey_v2_rehearsal_files
   ```

3. Record the digests before anything uses the files.

   ```bash
   (cd "$R" && sha256sum */deal.json */*.permit.json > recorded.sha256)
   recorded() { echo "$R/$1 $(grep " [ *]$1\$" "$R/recorded.sha256" | cut -d ' ' -f 1)"; }
   ```

4. Make the pools and decks again with the separate rebuild. They must be the same files.

   ```bash
   python -I -B tools/cube_v1/survey_rebuild.py $(recorded screen/deal.json) "$R/screen-rebuild"
   python -I -B tools/cube_v1/survey_rebuild.py $(recorded final/deal.json) "$R/final-rebuild" \
     --earlier $R/screen-rebuild/rebuild.json $(sha256sum < "$R/screen-rebuild/rebuild.json" | cut -d ' ' -f 1)
   cmp "$R/screen/pool.json" "$R/screen-rebuild/pool.json"
   cmp "$R/screen/decks.jsonl" "$R/screen-rebuild/decks.jsonl"
   cmp "$R/final/pool.json" "$R/final-rebuild/pool.json"
   cmp "$R/final/decks.jsonl" "$R/final-rebuild/decks.jsonl"
   ```

5. Run the screens and the repeats, one after another. The screens are compared by time, so nothing else should run on the machine.

   ```bash
   (for run in w1 w2 w4 w8 r1 r2; do
     python -I -B tools/cube_v1/survey_launch.py "$BINARY" $(recorded screen/$run.permit.json) || exit
   done)
   ```

6. Judge them. The verdict names the fastest worker count.

   ```bash
   runs=$(for run in w1 w2 w4 w8 r1 r2; do echo "--run $(recorded screen/$run.permit.json)"; done)
   python -I -B tools/cube_v1/survey_reader.py screen --out "$R/screen-verdict.json" $runs
   width=$(python -c 'import json, sys; print(json.load(open(sys.argv[1]))["width"])' "$R/screen-verdict.json")
   ```

7. Make the final run with that worker count, and judge everything.

   ```bash
   final=$(recorded final/w$width.permit.json)
   python -I -B tools/cube_v1/survey_launch.py "$BINARY" $final
   python -I -B tools/cube_v1/survey_reader.py survey --out "$R/verdict.json" $runs --run $final
   ```

**If a run fails:** the launcher exits with 1, and `<run>.log` beside the run folder says why. Exit code 2 means that it started nothing. No tool repeats a run or overwrites a file. Keep the folder, and start again from step 1 with a new `R`.

**If you press Ctrl+C:** the run ends at once. Its log and its folder stay, but `<run>.exit.json` is missing, so the reader refuses the run. Treat it like one that failed.

## The crash check

`crash_check.py` plays games on the real Cube list only to find errors of the survey program. Section 6.1 of the formats has its rules and its files. It needs Linux on x86-64. A real round needs its approvals first, and it never runs on a hosted machine. This page does not cover the approvals.

**Try the whole chain first,** on the machine of the round and with the made-up list. Make the binary and the files as in steps 1 and 2 at the top of this page. Then:

1. Write the plan of round 1, here with 8 workers and one main deal of 500 games.

   ```bash
   C=$R/crash
   mkdir "$C"
   python -I -B - "$R/final" "$BINARY" 8 $(git rev-parse HEAD) > "$C/plan.json" <<'EOF'
   import hashlib, json, pathlib, platform, sys
   folder, binary = (pathlib.Path(name).absolute() for name in sys.argv[1:3])
   deal, permit = (json.loads((folder / name).read_bytes()) for name in ("deal.json", "w1.permit.json"))
   inputs = {key: deal[key] and dict(deal[key], path=str(folder / deal[key]["path"]))
             for key in ("cube_list", "gaps", "removals", "card_ids", "reference_card_ids")}
   print(json.dumps(dict(
       schema="cube_survey_crash_plan/v1", purpose="crash_check_rehearsal", round=1,
       machine=platform.node(), workers=int(sys.argv[3]), mains=1, again=[],
       source_commit=sys.argv[4], executable_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
       policy=permit["policy"], inputs=inputs, approvals=[], approval_sha256=None,
       rehearsal=dict(first=5000, screen_count=20, final_count=500,
                      max_physical_decisions=100000, max_policy_steps=200000)), indent=1))
   EOF
   ```

2. Make the files of the round. This prints the digest of `ROUND-1.json`. Record it before the first game.

   ```bash
   python -I -B tools/cube_v1/crash_check.py prepare "$C" "$C/plan.json" | tee "$C/recorded"
   SHA256=$(cut -d ' ' -f 2 "$C/recorded")
   ```

3. Play the round.

   ```bash
   python -I -B tools/cube_v1/crash_check.py run "$C" 1 $SHA256 "$BINARY"
   ```

4. When every run is over, judge the round.

   ```bash
   python -I -B tools/cube_v1/crash_check.py judge "$C" 1 $SHA256
   ```

**Exit codes:** 0 without an error, 1 with one, 2 if the command was refused, 3 if the round has to wait. `run` can be called again with the same arguments. It goes on with the runs that are still due.

`run` prints how each run stands, for example `round 1, main-00: finished`. Here `main-00` is the name that stands for `RUN` below.

| `run` prints | What to do |
|---|---|
| `finished` | Nothing |
| `error` | Nothing. The round has failed, but its other runs are still played, to find more errors |
| `waits for its cause` | The run did not finish. Find out what ended the program. If it was something outside, such as a STOP, a power failure or a full disk, call `run` again with `--cause RUN "WHAT IT WAS"`. The run then starts again from its beginning. If nobody knows, use `--unclear RUN`, and it counts as an error |
| `waits for the end of the STOP` | The file `STOP` is in `$C`. Remove it when its reason is over, and call `run` again |
| `broken off` and a reason | The script itself could not go on, for example because the disk is full. Remove the reason and call `run` again. It then prints `error` or `waits for its cause`, or it starts the run if no start had been counted yet. If the full disk cut the start's row in `PLAYS.jsonl`, this row counts as 2,500 games. If too few games are left for the run then, `run` refuses with `limit`, and `judge --unfinished` closes the round |

**To stop a round,** make a file with the name `STOP` in `$C`. The script looks for this file right before it starts the program, and then about ten times a second. When it finds the file, it ends the program if that still runs, and starts nothing more. A start can still begin in the moment in which you make the file, and the next look ends it. A run that was cut short like this waits for its cause, unless it has an error already. If the program finishes by itself in the moment of that look, the run has finished like any other.

If a round cannot go on, `judge` with `--unfinished` closes it as it is. No other round is prepared or played before that. After a break, such as a power failure, call `run` once before `judge`, also before `judge --unfinished`. It closes what was left open, and with a `STOP` in `$C` it starts nothing.

Nothing more of a purpose is prepared or played after its round 10, or after a round 9 that passed or was judged before all its runs were over. Then only the owner can decide on more games. After a round 9 that failed and was played to its end, a repair and round 10 can follow.

No command repeats a run that finished. The only files that a command deletes are the digests of a start that did not finish, and the empty file `clean` at the first error.

**An error:** `errors.jsonl` in the folder of the run says what was found. If there is no such file, or if a row is cut off, the script could not write it down. Open it only to repair the error. No row, number or deck of a real round goes into an issue, a test or a pull request.

**The worker count:** play the same plan with other values of `workers`, each in a folder of its own, while nothing else runs on the machine. Take the count with the smallest `seconds` in `round-1/main-00/end.json`. For this, one run should take some minutes, so raise `final_count` if needed.

## The committed sample run

`tests/fixtures/survey_run_v1` is one finished run with a made-up list of real cards. The test `issue1342_survey_rehearsal_remakes_the_committed_run` makes it again. If a file differs, it fails and prints the new files. Four kinds of change do that:

- **Any change to the Eternal card table,** also a new card at its end, because the files hold the table's hash. Whoever changes `EXPECTED_ETERNAL` in `card_def.rs` renews the sample too.
- **A changed value in `survey_rules_draft.json`,** except `final_count`, which the test sets itself. Give that pull request the label `ci:full`, because files under `tools/` alone start no Rust test before the merge.
- **A change to the engine, the policy or its input that alters one of the four games.** A new engine rules number alone does not.
- **A changed stack limit in `A2_CAPS`** (`cube_b_census_v1.rs`), because every deck row holds it. `MAX_STACK_OBJECTS` in `survey_common.py` and `decks.jsonl` in `tests/fixtures/survey_deal_v1` have to change with it.

If the test names neither `run/ledger.jsonl` nor `run/games.jsonl`, the games are the same as before. If it shows `broken_check`, renew nothing: the program found a fault. If it names `SAMPLE_DEAL`, the games no longer end in both ways. Change that constant in `rehearsal.rs` until one game ends by itself and another reaches a decision limit, and run the test again.

Save the log of a CI job on x86-64 Linux as `job.log`, and replace the whole folder:

```bash
S=tools/cube_v1/tests/fixtures/survey_run_v1
rm -r "$S"
python -I -B - job.log "$S" <<'EOF'
import base64, gzip, json, pathlib, re, sys
log = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace")
packed = "".join(re.findall(r"survey_run_v1:([A-Za-z0-9+/=]+)", log))
for name, text in json.loads(gzip.decompress(base64.b64decode(packed))).items():
    path = pathlib.Path(sys.argv[2], name)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode("utf-8"))
EOF
git add -f "$S"
```

The `-f` is for `run.log`, which `.gitignore` would leave out.

`tests/test_survey_sample_run.py` gives the same files to the reader and the rebuild. Run it before you commit new ones:

```bash
python -B -m unittest discover -s tools/cube_v1/tests -p test_survey_sample_run.py
```
