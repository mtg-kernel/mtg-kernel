# FlatV9 B3 base matrix

`b3_base_matrix_v1.json` pins, for every run the action-coverage fixtures
check (`assert_admitted_v1` and `assert_renumbering_invariant_v1`, which
every run of the Python export also passes), the outcomes the base of this
change gives at each visited decision:

- `outcomes`: FlatV9, then the predecessor scorers FlatV4, FlatV7 and FlatV8
  (each with its own encoder and tensorizer), then FlatV3's encode, which
  reads the V3 cache design v8 B5 keeps at base's result. Each is spelled as
  the harness's `OutcomeV1` debug form: `Encodes`, `Refuses(<error>)` or
  `TensorRefuses(<error>)`. An empty list means the rebuilt session has no
  decision.
- `v9_digest`: the base FlatV9 tensor and pairing digest
  (`tensor_digest_v1`) when FlatV9 encodes at base.

Every outcome is taken at the visited decision itself, at its own substep.
On the base, the recorder rebuilds a Cube session fresh from the visited
state (`FastActorSessionV1::from_cube_v1_engine_windows_fixture_state`) and
replays the visit's `substeps`, the answers given earlier within its physical
decision, which a fresh rebuild does not restore, and checks that it reaches
the recorded `substep_index`. On the candidate, the fixtures score the live
decision directly, so a change confined to a later substep (the second
substep of a blocker scan, for example) is compared too.

The candidate's fixtures then require, exactly:

- FlatV4, FlatV7, FlatV8 and FlatV3 return the base's outcome at every
  visited decision (design v8 B3, B5);
- every base success's live FlatV9 tensors equal the base's digest or, for a
  row listed below, the digest of the rules version named there
  (refusal-only);
- the base FlatV9 refusals of each run equal the refusals its test lists.

## Rows that later rules changed

When a later rules version shows a value differently on purpose, the row gets
the new digest in `v9_digest` and is listed here with the base's. A
regenerated file has the base's digests again, so these rows have to be put
back.

- **Rules 97** (#1537): a copy shows the ward of the card it copies. At step 5
  of these four runs, Phantasmal Image or Superior Spider-Man is on the
  battlefield as a copy of Kappa Cannoneer, so its ward is 4 and no longer 0.
  Flash's sacrifice follows, and the later rows are as before. The new digests
  are those that the two table tests compute with rules 97.
  - `flash-image-both-p0` and `flash-image-both-p1`, step 5:
    - base: `fd0adcf4296f6cd75bba8fcff7c4e6650fd9b9ebbd8c55d0a77642bdaeb3809b`
    - rules 97: `34d603ac6eee3b1f0a1e559c57faf499f11efa6157744001d438d975ea756d93`
  - `flash-spider-man-both-p0` and `flash-spider-man-both-p1`, step 5:
    - base: `9718d841dbabcee0a1f3a346cfabca4adfc8a3b4cb80428751d09e5e989f4c61`
    - rules 97: `20e767e08470482af26b0d33706cd8f9d9ed38785f9bbd38748e4e17d4df3064`

- **Mox Diamond** (#1764), both `tinker-mox-diamond-without-lands-p0` and
  `tinker-mox-diamond-without-lands-p1`. Steps 0 through 3 are unchanged.
  At step 4 the chooser sees the selected card in the library without its
  position. After the player declines, the card has moved directly to the
  graveyard before Tinker finishes. At step 5 the graveyard therefore has
  Mox Diamond before Tinker. All five scorers still encode.
  - Step 4
    - Base `0015e362881b54085dc4750a0c53a68f6431cc2d237cde35ed7819bc4ee7b45c`
    - Updated `86b34f1a0967c6f38abe52bd7858dd7a3f38d8a1d16da9d54bc1b1a3ef31e085`
  - Step 5
    - Base `87334ff0ea96041a3e2a18194c15d49ba249e6ed90cea40f4a5b94fbd1b24279`
    - Updated `4e55d84943d93d041cabfa034507dd31241e9bb432d98f6efdc9288fbbc4d944`

## Regenerating

1. On the candidate, run the action-coverage suite with
   `MTG_KERNEL_FLAT_V9_B3_CORPUS_DIR=<dir>` set. Each checked run writes its
   visited states to `<dir>/<label>.json` instead of asserting. Each record
   also names its session settings (`session`) and its `visit_count`, and
   each visit carries its `index`, its decision's ids (its `substep_index`
   among them), its `substeps` (the answers given earlier within its
   physical decision), its `answer` (the row then applied, or null for a
   record's unanswered last visit) and `menu_sha256` (its exact menu), which
   `flat_v9_b21_on_recorded_states` (`MTG_KERNEL_FLAT_V9_B21_STATES_DIR`,
   with the required independent visit count
   `MTG_KERNEL_FLAT_V9_B21_EXPECT_VISITS`) needs to reach and check the
   recorded decision. The rehearsal recorder
   (`flat_policy_v6/recorder_v1.rs`, `MTG_KERNEL_FLAT_V9_B21_RECORD_DIR`)
   writes the same form.
2. In a checkout of the base, add the recorder test that reads that
   directory: a module beside `flat_v9_live_guard_tests.rs` that rebuilds
   each state with the base's `from_cube_v1_engine_windows_fixture_state`,
   replays the visit's `substeps` to its recorded `substep_index`, scores it
   with the base's FlatV9 (`encode_current_flat_scoring_decision_owned_v9`
   and `NativeFlatTensorizerV9`), FlatV4, FlatV7 and FlatV8 (`owned_v4` with
   `NativeFlatTensorizerV4`, `V7` and `V8`) and FlatV3 (`owned_v3`), hashes the
   FlatV9 tensors as `tensor_digest_v1` does, and writes this file to
   `MTG_KERNEL_FLAT_V9_B3_MATRIX_OUT`. The base is never committed to.
3. Copy the result here and rerun the suite without the corpus variable.
