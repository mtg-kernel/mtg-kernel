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
- every base success's live FlatV9 tensors equal the base's digest
  (refusal-only);
- the base FlatV9 refusals of each run equal the refusals its test lists.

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
