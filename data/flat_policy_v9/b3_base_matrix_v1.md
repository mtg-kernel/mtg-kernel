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
- **Rules 104** (#1675): Phantasmal Image can copy only creatures that were
  on the battlefield before it. In these ten runs, other cards enter together
  with it, and its list no longer has those. So the menu at each of these
  steps is shorter. The new digests are those that the three library tests
  compute with rules 104.
  - `legend-waiting-trigger-p0` and `legend-waiting-trigger-p1`, step 0:
    - base: `495b615bae22cbb997d8fc2fce8bb713fcf907854d70618b09407556ee67b368`
    - rules 104: `65c078fa1ac0c9bcc96440c30fe833a4a66e866c3793596d5a3fe2686ad67294`
  - `seven-legends-p0` and `seven-legends-p1`, step 0:
    - base: `91aa36aaeee3636b9630c3a161951090b4b1894aa340afda23d2165d500bf3cd`
    - rules 104: `77295966abada2b48cec4ae20a208259e5ca6077924fceb489269fc6ffd20169`
  - `seven-legends-p0` and `seven-legends-p1`, step 1:
    - base: `731994457acae4008a57c36949a5e25b042c42c66af14e1fdb76f0419c47a561`
    - rules 104: `aeb54cbca020e4de2318bc02a5fc4fa38d68316d84adb25b9a40934ab75e9106`
  - `seven-legends-p0` and `seven-legends-p1`, step 2:
    - base: `bdfdd1902530aff11a5888cbe6e8ce0a31cef0310c8c887eb381bd591bf8bfff`
    - rules 104: `05c1345e4036b74056069ac6774cbf601a5083ada846e5578d426f5c3325211f`
  - `seven-legends-p0` and `seven-legends-p1`, step 3:
    - base: `6a0b17836a477147f576ef7eef1239f6f73410bca39cf7ffc96ffc767c21e78c`
    - rules 104: `aa32c662dbd0d269ff805e48d5904c771a3fc1a4a6a3c4388af30300e3d6d340`
  - `seven-legends-p0` and `seven-legends-p1`, step 4:
    - base: `81639c57b1b39e56ed8c9110f915da892153eb12c18502e7b1181ef590ce7ef9`
    - rules 104: `e55e6da8f46151341ee281d657d11ce851d9086012203742e6b890459a3b904d`
  - `seven-legends-p0` and `seven-legends-p1`, step 5:
    - base: `500ac97b3271be7b08b1e622fba32873d799655971df15284192b743c3a7b025`
    - rules 104: `9342251ed437d06cb2adeef4aaca68a3921b87faff665fb3b059844ffe9947d3`
  - `show-and-tell-legends-p0` and `show-and-tell-legends-p1`, step 5:
    - base: `5521e1c298644b2442874a616f54fc72b67660ecb537061548d55dfc4b611536`
    - rules 104: `a75b99e4a9371d30fa564964b972156bd27d2d78511c29803f1b527d8294ee69`
  - `show-and-tell-legends-p0` and `show-and-tell-legends-p1`, step 6:
    - base: `46c410617d7df17ad3382cd940f07170eba68b1c0514d72fb19c9fef4cb531e8`
    - rules 104: `c6b50d9bf5c8e6c44280e5794fc0fc27d82e81a4b196014b3964bbafd2be6f4e`
  - `two-groups-one-controller-p0` and `two-groups-one-controller-p1`, step 0:
    - base: `6fa9bf9872bacd451e9df4139161ace0702074afb7ae0852d8702b31d3179508`
    - rules 104: `f2d8e216cc35cafb439350d1d9f91a7cc99347ee7df62e6393dacd08aa47a247`
  - `two-groups-one-controller-p0` and `two-groups-one-controller-p1`, step 1:
    - base: `bf8f527fc4d7a22170482860c47e750fc4283c6b0e5ad4c9df74141d581f94d8`
    - rules 104: `1d6cdcfcfddeab439d81787268112484765bf92fadfb8b366b4894665526c0c2`
  - `two-images-legend-p0` and `two-images-legend-p1`, step 0:
    - base: `54eae0eb6a2b848196fc08a4b686c65afb757d2648d25fc8ed1f5187511ee143`
    - rules 104: `4905cad9b78bbf40b645b2307bdc74423885e52d0f1b7b7fd5e8f0a79ea6b64d`
  - `two-images-legend-p0` and `two-images-legend-p1`, step 1:
    - base: `166112e37caa3f7c0061513471d0dff148b8f1fe75567ad13d9860060f4b2900`
    - rules 104: `c7d992c622b0416cd1afe5a427f8dd58d7325f0ab95ea376f64f653fe6e74215`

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
