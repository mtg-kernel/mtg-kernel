# E4 M1 correction record (round-5 review NITs)

The E4 M1 exit was signed at head `597af23a188ae35d8875676ac7534eb2c925ba5b`, with exit package r7 (manifest `67c279f5f90d3541e4441d8bf75eac88a2bb1dc31caf14a7065aaed6a9d8ee61`). The round-5 review left two NITs. This record corrects them. It changes one test and no production code. The signed records are unchanged; this file states what they should have said.

## 1. The R7-1 test on Linux without O_TMPFILE

`a_resident_log_under_the_run_root_is_refused` unwrapped the first accepted log unconditionally. On Linux without `O_TMPFILE` (another architecture, or a file system without it), the log is refused by design, so the test failed instead of checking the refusal.

Fix (test only): when that refusal occurs on Linux, the test checks that it named no file and that a log under the run root is still refused. It then skips the checks that need an accepted log and prints why. Every other system, and Linux with `O_TMPFILE`, runs the test as before.

## 2. Wording in the package records

The digests, commands and commits in these records are correct. Only the descriptions are wrong.

| Record (package r7) | sha256 | Says | Should say |
|---|---|---|---|
| `receipts/alias-copies-597af23a-lib.json`, line 9 | `add596fbd2b1735f659ea80fe6a63326fadf8cecd572ef42de150ee62791c738` | "process-death (runner v3's children) and cubin-qualify (config emission) commands" | "process-death (runner v5's children) and CUBIN-mode (config emission) commands" |
| `receipts/alias-copies-597af23a-prod.json`, line 39 | `060551aaf4494076ac7a312ab50b668b1eb2d55617fd705217f567d03fb673de` | "run directly by the cubin-qualify command" | "run directly by the CUBIN-mode command (`MTG_GPU_BATCHED_CODE=cubin`)" |
| `runs/lib-test-build-597af23a/BUILD-MANIFEST.json` and the pinned test harness `9ed1a94f`'s BUILD-MANIFEST.json (both note fields), line 5 | `8afbd2cb12ce36ae5309b95c3e98004fd6b0ce7ef408a5b62cad7ca9b188284c` | "at the round-6 head 597af23a" | "at the round-7 head 597af23a" |
| The pinned training binary `8c1c1b0c`'s BUILD-MANIFEST.json, line 5 | `952dbf9699e2b5820e2a3bd0b45c65c7fcd00f66d76bfd818be5e1f8c88bb5e6` | "at the round-6 head 597af23a; the binary of the production cubin-qualify runs" | "at the round-7 head 597af23a; the binary of the production CUBIN-mode runs" |

The round-7 commands are runner v5 (`m1_process_runner_v5.py`) and the CUBIN-mode command (`run-cubin-597af23a.cmd`). Both are in package r7's `tools-r7/`.
