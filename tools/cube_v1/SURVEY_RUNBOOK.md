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

## The committed sample run

`tests/fixtures/survey_run_v1` is one finished run with made-up cards. The test `issue1342_survey_rehearsal_remakes_the_committed_run` makes it again. If a file differs, it fails and prints the new files. Three kinds of change do that:

- **Any change to the Eternal card table,** also a new card at its end, because the files hold the table's hash. Whoever changes `EXPECTED_ETERNAL` in `card_def.rs` renews the sample too.
- **A changed value in `survey_rules_draft.json`,** except `final_count`, which the test sets itself. Give that pull request the label `ci:full`, because files under `tools/` alone start no Rust test before the merge.
- **A change to the engine, the policy or its input that alters one of the four games.** A new engine rules number alone does not.

If the test names neither `run/ledger.jsonl` nor `run/games.jsonl`, the games are the same as before. If it shows `broken_check`, renew nothing: the program found a fault. If it names `SAMPLE_DEAL`, the games no longer end in both ways. Change that constant in `rehearsal.rs` until one game ends by itself and another reaches the limit, and run the test again.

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
