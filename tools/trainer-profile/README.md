# A recorded profile for the Cube trainer

The compiler makes a faster trainer if it knows which code a training uses. This tool records that once, with made-up games, and checks the result. The trainer still computes the same: every result file has to be the same with and without the profile.

Time per update against a trainer without any compiler flag, on hosted machines, with decks from cards that the recording did not use (runs [51271247349](https://github.com/mtg-kernel/mtg-kernel/actions/runs/51271247349), [51271314809](https://github.com/mtg-kernel/mtg-kernel/actions/runs/51271314809) and [51248698315](https://github.com/mtg-kernel/mtg-kernel/actions/runs/51248698315)):

| Build | Without the card table | With the card table |
|---|---|---|
| A profile, the default | 0.764 | 0.785 |
| `x86-64-v3` and a profile | 0.755 to 0.781 | 0.759 to 0.781 |
| `x86-64-v3` alone | 0.986 to 1.008 | 0.969 to 0.988 |

The profile makes the difference. The processor type alone brings almost nothing, so the default is a profile without one.

## Record

```sh
gh workflow run trainer-profile.yml -f branch=BRANCH
```

The run builds a recording trainer from that branch, trains with it and keeps the artifact `trainer-profile` for 90 days:

- `trainer.profdata`: the profile for the compiler
- `manifest.json`: source, compiler, command, flags, games left out, processor, and the SHA-256 of the other files
- `functions.json`: the functions that ran, and those left out of the profile on purpose
- `recorded.profdata`: the recording with all functions

Then it builds a trainer with the profile and lets the trainers train in turns on one machine, with cards that the recording never saw. The run fails if the profile does not fit, or if a result file differs in anything but the times and what follows from them. That is the share of each worker, and the hash of a file that holds times. The tool checks those: all workers together must have done the same jobs, each worker must list as many games as it counts, and each hash must be the one of its file or program. The artifact `trainer-comparison` has the seconds per update and lists the fields that may differ. `-f check=false` stops after the recording.

By default all trainers run on every x86-64 processor. With `-f target_cpu=x86-64-v3` the recording trainer and the two compared ones are built for that type, and a third one without any compiler flag joins the comparison (`-f portable=false` leaves it out). The recording and the final build always need the same processor type.

Functions with a separate version per processor type are left out of the profile (`LEFT_OUT` in `trainer_profile.py`). A recording on a processor with AVX-512 would tell the compiler that nobody uses their AVX2 versions.

## Use it in a final build

1. Fetch both artifacts by the number of their run, and compare the SHA-256 of `manifest.json` with the one in the run's summary. All folders here lie outside the checkout, which has to stay clean:

   ```sh
   gh run download RUN --name trainer-profile --dir ../profile
   gh run download RUN --name trainer-comparison --dir ../comparison
   echo "SHA256  ../profile/manifest.json" | sha256sum -c -
   ```

2. Let the tool build. `--comparison` makes sure that a trainer with this profile wrote the same result files as one without it. `--bin` and `--example` add further programs. If the recording had a processor type, add the same `--target-cpu`. `CARGO_BUILD_JOBS` limits the number of jobs.

   ```sh
   python3 tools/trainer-profile/trainer_profile.py build --kind guided --profile ../profile \
     --comparison ../comparison/comparison.json --target-dir ../target --output ../guided --bin expanded_deck_training_v1
   ```

The tool first compares the files of the profile, the source, the compiler, the Cargo command and the processor type with the manifest. Then it builds in a new folder and proves that the profile guided the compiler. The output folder has the programs, the log and `build.json` with the SHA-256 of each program, of the profile and of the comparison. Without the proof there are no programs.

Don't run Cargo with the profile by hand: by default the compiler says nothing if a profile does not fit, and the log of another build would prove nothing.

## What makes a profile useless

The compiler looks up each function by its name, and the name contains a hash. By default it says nothing if it finds none of them. The hash changes with

- another Cargo command: with or without `--target`, other features, another release profile (LTO, codegen units)
- another kind of target: the functions of a test build (`cargo test --lib`) have other names, so this profile cannot serve one
- another compiler version

A changed source can keep the names and still make the counts wrong. So record again after each of these changes. The compiler flags change no name.

The proof after a guided build: with `-pgo-warn-missing-function` the compiler names each function without counts. The tool looks at the functions that the finished trainer contains. The compiler must have named those that were left out on purpose. Those that ran in the recording must have exactly the recorded names, and the compiler must not have named them. In a real build that held for 3,729 of 3,739 functions. The proof covers the trainer. The other programs of a build share its library, but have code of their own too.

## Made-up games

`cards.json` has a recording half and a timing half without a common card. Each pair of games gets two decks of its own from its game number. `cannot_play_yet` names the cards whose games often stop early, with the reason. Delete a line there once the trainer can play the card.

If the trainer refuses a game, the tool leaves it out together with the second game of its pair and starts again without them. The manifest names both. A refusal means that the encoder has no words for something in the game, or that the game did not end by the rules. More than 24 games left out are an error, and so is every other end of a training: an error of the network, a full disk, a panic, or a game that never ends. The message then names the open games, and the card of an endless one belongs in `cannot_play_yet`.

No game uses a card of the real Cube list. The training with the card table reads the Cube's own table, because the trainer accepts no other.

The tests are in `tools/ci/tests/test_trainer_profile.py`.
