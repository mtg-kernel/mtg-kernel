"""W5 chain controller (collab LANES/lead/W5-DESIGN.md v1.3 sections 2, 2.1, 2.2, 6, 8 and 9; amendment A1).

Plans, runs and supervises a node's W5 chains on top of the guarded launcher (`w5box.py`, E10) and the retention,
budget and selection rules (`retention.py`, E7). Stage 0 qualification chains, Stage 1a (C and X8 pairs) and
Stage 1b (XS, paired with Stage 1a's C chains, beside the frozen filler) all go through it.

  chains.py plan --inputs INPUTS.json        arm files, w5box launch plans, `w5-chain/v1` manifests (idempotent)
  chains.py launch --plan PLAN.json          box outages that hold the stage's first chains until every box is full
  chains.py run --plan PLAN.json --chain NAME [--qualification LABEL --max-wall-seconds S] [--accept-lower-bound R]
  chains.py supervise --plan PLAN.json [--loop SECONDS]
  chains.py status --plan PLAN.json
  chains.py end --plan PLAN.json --chain NAME --reason TEXT [--boundary B]
  chains.py segcheck --plan PLAN.json --arm ARM --out RECEIPT.json
  chains.py clean-fillers --plan PLAN.json [--apply]
  chains.py throughput --plan PLAN.json --arm ARM --label L --updates N --out RECORD.json [--counts 1,6]
  chains.py throughput-mix --plan PLAN.json --slots C,CP,CS,... --label L --updates N --out RECORD.json [--counts 3,6]
  chains.py throughput-compare --baseline RECORD.json [...] --candidate RECORD.json [...] --out REPORT.json
  chains.py stage0-exit --record RECORD.json [--record ...] [--r-nom-usec R] --out REPORT.json
  internal: `_drive` and `_filler` (started by w5box inside a box), `_replay` (started by supervise)

**Inputs** (`w5-chains-inputs/v1`, written by the lead at freeze): `stage` (0, 1a, 1b), `label` (default
stage<stage>), `node`, `root` (the node's W5 root, one volume), `cgroup_root`, `isolation`, `host_class`, `layout`
(`w5box.py layout --out`), `python` (the interpreter w5box pins as the chain binary), `trainer`
(native_expanded_training_run_v1), `container_tool` (checkpoint_container_v1, weights snapshots), `base` (the prepared
30/50/20 opponent-schedule base), `frozen` (the section 8 freeze record, required in Stage 1), optional `byte_cap`,
`x_cap_seconds`, `r_nom_usec`, `c_wall_seconds` (Stage 0 only; Stage 1 is the frozen 7 days), `box_slots`
(independent Stage 0 plans: the layout slots the plan owns, w5box "Box subsets"; its chains use only those slots and
`throughput` measures one box, then all of them), and
- `arms`: per arm (C, X8, XS, and always F, the frozen filler): `parent` (dose record: the source the chain starts
  from), `workers`, `memory_max_bytes`, `bytes_per_update`, optional `segment_updates`, `base` and `throughput`
  (a `w5-box-throughput/v1` record), for C-recipe arms optional `record_envelope` (`zstd1`: the trainer seals every
  trajectory and checkpoint in one zstd frame of its exact bytes, mtg-kernel `record_envelope_v1`; same states, about
  a fifth of the bytes) and optional `verified_reads` (`resident`: the trainer reuses bytes its process already
  verified against a pin instead of rereading them, mtg-kernel `verified_bytes_cache_v1`; same states and bytes,
  less memory traffic per update), optional `follow` (`true`: the chain's consecutive segments run in one trainer
  process, mtg-kernel `--follow`, section "followed trainer" in the code; same configs, states and receipts;
  C-recipe chain arms without a ladder or resident reads; outside the recipe identity, so a running chain can
  take it or drop it through a re-plan), optional `persist_sync` (`"syncfs"`, scratch arms only: persist makes a
  segment's copy durable with one syncfs(2) of the root's filesystem before its marker, instead of one fsync per
  file and per directory; same bytes and order of durability; outside the recipe identity), optional `keep_offset`
  (`{b0, end_update, shape: "linear-v1"}`, qual.py: every episode with an `opening` carries `london_keep_offset =
  b(u)` while the chain's update u (counted from 0 at its first segment, so from the fork point) is below
  `end_update`, and no such field from there on; C-recipe arms only, on a base whose every episode has the London
  opening and its modes and whose loss and backend are the plain CPU GAE update; part of the recipe identity only when
  present, so a started chain refuses a changed schedule; `b0` is a
  number or a list of 7, one lean per number of mulligans the acting seat has already taken), optional `pass_offset`
  (`{b0, end_update, shape: "linear-v1"}`, qual.py: every episode with `priority_windows` carries the trainer's
  `priority_pass_offset = b(u)` on the same terms; C-recipe arms only, on a base whose every episode has
  `priority_windows` with an action-window seat and the plain CPU GAE update; recipe identity only when present),
  optional `postboard_exposure` (`{share: [n, d], max_swaps, rule: "uniform-swaps-v1", seats:
  "learner-and-current-v1", keep_ids}`, qual.py: a share n / d of the chain's episodes are post-board games, in which
  the learner seat and a current-policy opponent seat play their registered 75 with 1 to max_swaps cards exchanged
  between mainboard and sideboard, never taking out a card id in keep_ids; drawn per (seed root, update, slot);
  C-recipe arms only, on a game-one base with exact 60 and 15 registrations; recipe identity only when present),
  optional
  `pregame_advantage` (`"terminal_v1"`, qual.py: the trainer's loss_selection key, the pregame decisions' advantage
  and value target from the terminal result; C-recipe arms on a London base with gamma 1.0; recipe identity only when
  present), optional `pregame_announcement_step_scale` (a number s, 0 < s < 1, only with `pregame_advantage`: the
  trainer's loss_selection key that scales the pregame announcement rows' part of the optimizer step after Adam's
  normalisation, qual.py; recipe identity only when present, so a started chain refuses a changed value; the earlier
  key `pregame_advantage` + `_scale` is refused by name), for a
  scratch arm optional `mull_monitor` (`true`: the reaper appends one line per iteration to
  `<segment>/opening.jsonl` before it deletes the trajectories, for `mull_monitor.py`'s descriptive reading; needs a
  base with openings; not part of the recipe, pinned in the arm's tool shas only when set, so other arm files keep
  their bytes), for X arms `budget`, `coefficient`, `dose`, and for a CG arm (P-grow, independent
  Stage 0 plans) `ladder` (`stride`, `roster_max`, `replaces`, `test_stride`, and for a fork `history`: pgrow.py;
  the base's fixed-parent share plays a per-segment roster drawn from the chain's own checkpoint ladder, each state
  verified before use; `start_member: false` for a parent without a checkpoint), and for an extra C-recipe arm of an
  independent Stage 0 plan optional `initial_opponent` (`segment-start`: the base may use the `initial` kind, the
  segment's start state) and a fresh parent (a dose record with `"fresh": true` and no checkpoint: a fresh-init
  lineage, the play import pinned; G(i) references, collab LANES/refs-20261110);
- `chains`: name to `{arm, slot, seed_root, pair}` (F: a filler box, no pair, run by supervise through `w5box.py
  fill`, not by `run`; XS in Stage 1b: `partner`, the Stage 1a C
  chain in the same root; Stage 0 chains may omit the pair, e.g. a box throughput run with every box on one
  seed root, since a `w5-box-throughput/v1` record binds the arm file and needs identical work per box). An
  independent Stage 0 C-recipe chain may name `carry` (a `w5-chain-carry/v1` record from `chains.py carry`): it then
  continues another chain from that chain's persisted boundary B with the same global update numbering, seed root
  and wall ("carried continuations" below); the arm must equal the carried recipe except the trainer build.
  chains.py carry --manifest OLD/chain.json --boundary B --objects DIR --out CARRY.json   (reads OLD only)
Stage 1 rules checked: seed roots `w5/chain<i>` (pair i) and `w5/filler<slot>`; 1a pairs C with X8 and 1b XS with
F, every box used, half per arm; F starts from C's parent; X chain i's configs share every iteration (episode ids,
deal seeds, seats, opponents) with C chain i's and differ only in the search block and resource keys (XS: the same
iterations; its parent and S recipe keys are reported).

**Pins.** w5box pins the interpreter (argv[0]) and the arm file (the "config"), so a box throughput record binds
an arm, not a chain. The arm file (content-addressed, `plan/arms/<ARM>-<sha12>.json`) pins the trainer, base,
parent, freeze record and every Python file the in-box driver loads; the driver refuses at start on any change, and
checks the trainer before each segment. `run` checks every plan pin before it calls w5box.

**Segments.** As EX1 Stage F (tools/ex1/stagef.py): native resume revalidates every completed iteration of a run,
so a chain is consecutive native runs, and bulk leaves only finished ones. Segment s covers global updates
[s L, (s + 1) L): `xact.build_config` at offset s L (episode ids, seeds and the placement key from the seed root and
the global update), its initial source the previous segment's last source with its last output checkpoint. The
driver writes the config, appends `{config, offset, root, updates}` to the manifest (atomic rewrite), and runs it.
A chain has no planned length: C stops at its wall, X at R_i (or the cap); a filler runs until it is stopped.

**Lag** (mtg-kernel `collection_policy_lag_v1` in an arm's base; off in every chain until a signed declaration).
Each batch after a chain's first is played on the state before its update's input, so every continuation (a
segment after the first, a filler's, segcheck's seg-b) passes `collection_policy_lag_carry_v1`, the source the
previous segment's last update started from (`next_carry`), and one without it is refused by name rather than
silently starting a fork. A run from state b reads state b - 1: rolling retention, the look and the PRUNE
manifest's endpoint keep b - 1 wherever they keep b (`retention.behaviour_predecessors`; the chain's pinned arm
decides, `retention.arm_lag`), a scratch segment keeps
its two newest full states while it runs and when it is persisted, a filler of one-update segments keeps one more
segment. Endpoint replay of a lag chain is refused in this release (`retention.LAG_REPLAY_REFUSED`), before
anything is written; a lag endpoint is a kept one.

**In-box driver** (`_drive`, the chain process w5box meters; its own CPU, a few configs and hashes per segment,
is part of the chain's ledger in every arm). Per segment: END, STOP (`<root>/STOP` or `chains/<name>/STOP`: stop
at the next segment boundary; `w5box.py kill` stops at once) and byte guard admission (a fresh verdict whose
ceiling for this chain, fixed at supervise's census, is above the segment's index); an interrupted iteration
is moved aside (mtg-kernel#336). C: from `launched_unix` (the first start) plus the C wall, the trainer is killed
and the chain ends at its last completed boundary (END `c-wall`). X: a trainer that stops at the ledger source's
`stop_at_usec` (resume to R_i) ends the chain (END `x-stop-at`). Any other failure writes FAILURE.json and exits 8;
whether it is a chain failure (section 7.4) is the lead's call (`end`), except an OOM kill, which `run` records.
Every close of a chain's instance (END, failure, STOP, kill, a qualification wall cap) leaves its box an outage in
w5box's node log (the plan marks each chain spec `handoff: true`), so the node's other measured chains hold until
the chain restarts in its box or, once it has ended, a verified filler takes the box; a Stage 0 run that stops
without an END keeps its box held until it reruns or the lead ends it.

**Supervise** (per node, off the boxes; one at a time). Each cycle: index every measured chain; the 50% R_nom look
boundary (`r_nom_usec`, frozen in Stage 1) is recorded and protected from every prune; for each pair, before C ends,
`retention.decide` (projection over the C wall): the snapshot window (from the first boundary at 0.85 R-hat, cut
with the container tool, kept open until R_i is final or 30 GB of snapshots), pause (`w5box.py pause --now` once),
stop at the X cap (END `x-cap`, kill; enforced before X's first update too); once C ends (END) and its instance
closes, R_i = its final closed ledger (at its wall) or the ledger at its last valid boundary (an early end): a
paused X resumes with `{"stop_at_usec": R_i}`, a running X without that stop is paused and resumed with it, an X
past R_i ends (END `reached-r`, kill). When both chains have ended and no instance is open: endpoints (C: its last
valid boundary; X: the first valid boundary at or past R_i, else its last valid one, labelled under budget; a failed
or lead-ended X: its recorded last valid boundary, under budget), `retention.select`, a replay where the state is
gone (run detached by `_replay`, then `verify-replay`), the PRUNE manifest (look checkpoints kept), and the pruned
files moved to the same-volume hold folder `<root>/hold` with a move manifest, purged after `hold_days`. Then the
rolling retention of running chains (`retention.plan` / `apply`); kills retried for ended chains still running;
occupancy (a box whose measured chain has ended, and every filler box, holds the frozen filler while the stage runs,
through `w5box.py fill`, which stops once all measured chains have ended); the byte guard verdict
(`<root>/GUARD.json`).

**Implementation choices** (not design constants):
- Segment lengths: C 256, X8 and XS 16, F 64 updates (C's hot trajectories over 64 segments stay near 16k updates;
  X's segments are minutes long). Plan refuses 64 x L x bytes_per_update above 60 GB per chain (section 9).
- Rolling retention deletes directly: it removes only regenerable files (retention.py: checkpoints by replay
  against the recorded hashes, trajectories by recollection), at about 15 MB per C update, which no hold folder
  could keep. Post-selection PRUNE moves go through the hold folder (7 days).
- X running wall (the cap) = open w5box instances minus the chain's own pauses, from its ledger; node freezes and
  restarts' gaps are not subtracted or added respectively.
- C's wall is calendar time from its first start; at the deadline the in-flight update is discarded (C updates
  are about half a second).
- Cadences: driver trainer poll 1 s (C only), guard verdict valid 15 minutes, a driver waits up to 30 minutes for
  one (then exits 7), looking again every 30 s; supervise default 60 s. Off Windows (FAST_GUARD_WAITS) a driver
  refused only at its ceiling in a fresh `ok` verdict looks again every second, and `supervise --loop` starts its
  next cycle early (at least 2 s after a cycle) once a chain of its fresh `ok` verdict without END or STOP is at most
  one admission from its ceiling (counts read every second), so a chain whose GUARD_SEGMENTS segments are shorter
  than a cycle waits about a cycle's own time, not the loop. On Windows, where a reader can be refused while another
  process replaces a file and these tools run only in tests, the waits are 30 s and the full loop, so no file is read
  more often there. One running plan per node (the guard counts its chains).
- Fillers (`_filler` in a paused box, an ended box or a filler box) start fresh from the C parent at update 0 and
  delete each segment once the next one finishes; their trees go with `clean-fillers` at the stage's end. A box
  left by an ended chain becomes an outage when supervise's next cycle starts `w5box.py fill` (`--empty-since`
  records the chain's close, so the unfrozen gap of at most one cycle is on record).
- Byte guard: each verdict reserves 5 segments per measured chain (one in flight, GUARD_SEGMENTS = 4 admitted)
  and two F segments per box (fillers do not wait on the guard; their hot set is bounded). A verdict issued early
  reserves the same: its census reads every chain's count before the bytes are counted, so what it covers does not
  depend on the time since the last verdict.
- `supervise --loop` also keeps finished segments' byte totals (`retention.ByteCounter`): the guard walks only the
  rest of the root each cycle; every deletion or PRUNE move from a finished segment (any W5 tool's) moves the
  segment directory's modification time forward and the segment is counted again; every 6 hours it recounts them
  all (a segment changed by hand is reported).
- Replay sample (section 7.5.6, tools/w5/replay_sample.py): each cycle stages the selected updates of Stage 1's X8
  and XS chains (zstd, inside the W5 root, so the byte guard counts it) before rolling retention, which keeps the
  files of any selected update not yet staged; each verdict reserves the frames of the selected updates it may
  admit. `replay_sample.py ship` copies the staging to E: with hash checks and the per-arm quota.
- `supervise --loop` keeps each chain's index in memory across cycles (`retention.IndexCache`): a cycle reads only
  the index file's new lines and the receipts past them, and the rolling plan and the guard skip records whose
  full-state files are all gone and old segments whose trajectories are gone (nothing writes into a completed
  iteration again), with the same decisions as reading everything. A one-shot `supervise` reads everything. The
  cache keeps each record's line offset, length and CRC-32 and its scalar fields (60 bytes a record) and parses a
  whole record from its line only when it is read, so the supervisor's memory stays small for chains of millions
  of updates; a cached line rewritten in place stops the cycle (the index is append-only). `supervise
  --guard-only` is a recovery mode for independent plans without pairs that keeps the guard published with no
  retention, pair step or hold purge (`cycle`).

**Box throughput** (`throughput`, Stage 0, COMPUTE-POLICY items 2 to 5): writes the `w5-box-throughput/v1` record
w5box's guard requires for one arm of a plan. Each phase (default: one box, then every box of the layout) is a
Stage 0 plan derived from the plan's own inputs, so the arm file, filler, environment and w5box launch
specification are byte-identical and the phase binds what the plan launches (checked: equal throughput bindings).
Its chains (`<label>-<arm>-p<count>-s<slot>`, the plan's first count slots, all on one seed root, default
`w5/throughput`) run fresh through `chains.py run` in qualification mode, under this command's own supervise
cycles without fills; the node runs whole until every box has completed N updates (so each box's window has every
other box busy), then every chain ends at once (STOP files, then w5box kills: a chain ended alone would leave a
handoff outage freezing the rest), and a chain that exits before every box is done fails the phase.
Per box: updates N, the ledger at boundary N (in-box CPU), the in-box wall from the instance's start to boundary
N less node-frozen intervals (a phase's first chains start held until every box is occupied), and identity rows
(the after-state hash of every boundary 1 to N), which must be equal in every box of every phase. The record also
carries rates, in-box utilization (CPU per wall over the box's threads), each box's chain `memory.peak` and the
node's lowest MemAvailable and highest Committed_AS while the phase ran. A passing record goes to `--out` and the
qualification chains' segment trees (regenerable bulk) are removed; a failing one goes to `<out>.failed.json`
with every tree kept. `stage0-exit` reads records of several arms and reports, without deciding, the Stage 0 exit
numbers of section 6: per arm in-box utilization, R_nom (given, else provisional: the C record's mean full-node box
CPU rate x 7 days), each X arm's projected days to R_nom, and where the worst X arm falls in the declared
response (launch; cap ceil(1.2 x days); 3-core boxes; stop). Choices (not design constants): N is whole segments,
at least two (so per-segment startup is in the window); a projection uses the arm's mean full-node box rate (the
slowest box is reported beside it); a single-arm full node stands in for Stage 1's mixed node.

**Durable throughput** (mtg-kernel#600; a companion to the box rates, which no guard reads). The in-box driver appends
a commit line (`w5-segment-commit/v1`, fsynced) to `chains/<name>/durable.jsonl` only once a segment's records are
durable on the root volume: a native segment once its trainer has exited with `completion.json` (the trainer
publishes every receipt durably), a scratch segment once `persist` has renamed its copy in and synced the parent
directory (also when `scratch_settle` finishes an interrupted swap or persists late), and a wall-cut or stopped
segment with its short boundary. A line names the segment, its offset, its boundary and that boundary's after-state
hash, the w5box instance and how it was committed; the config gzip after a scratch commit is a separate
`housekeeping` line (configuration housekeeping, outside the durable contract). A driver start commits a durable
segment that the previous driver left without its line as `recovered`, at its own later time. A phase ends once
every chain's commit log covers boundary N; a file test (`complete.json` exists, not mounted) can see an unmounted
scratch segment before its copy is renamed in. Each phase carries a `durable` block (`w5-durable-window/v1`): the
phase's target updates (N per chain) over one common wall from before the launch hold to the last chain's commit of
boundary N, so launch skew, segment startups, final publication and any recovery fall inside it. Per chain and per
arm it reports the committed counts and times, the lag from the native receipt of boundary N to its commit,
overshoot past N (never counted), launch and completion skew, and repeated or torn lines. Node-frozen seconds inside
the window and teardown after it are reported, not subtracted, along with the clock and poll resolution. A chain
short of N leaves the block incomplete, with no rate; a commit log that contradicts itself or the index stops. The
record summary sets each phase's durable rate beside its box rate sum, and a failed record keeps the failing
phase's block.

**Mixed occupancy** (`throughput-mix`, mtg-kernel#600; a companion record that no guard reads, so `throughput` and
its record stay as they are). `--slots` names one measured arm of the plan per box slot of the layout, at least two
arms (e.g. `C,CP,CS,C,CP,CS`). Each phase is a Stage 0 plan derived from the plan's own inputs, as for
`throughput`, and is checked to bind the plan's own launch specification for every arm it runs. The phases: one
serial phase per arm (`<label>-<arm>-solo`, the arm alone on slot 0), then each `--counts` k (`<label>-mix<k>`, the
arms of slots 0 to k - 1; counts rise from 2 to every box, default every box only). Every chain runs on one seed
root, so a chain's work depends only on its arm: every box of an arm, in every phase, must reproduce that arm's
serial identity rows, and different arms are never compared. N is whole segments of every arm, at least two. The
`w5-mixed-occupancy/v1` record keeps each phase's boxes, durable block and chain arms. Its summary gives the
full-layout phase's fixed-mixture durable rate and, per arm, the durable rate, the box rates against the arm's
serial box (interference) and CPU-seconds per update. A mismatch within an arm, or an incomplete durable window,
fails the record (`<out>.failed.json`).

**Comparisons** (`throughput-compare`): baseline and candidate records of one schema (box throughput or mixed) and
one workload. The records must agree on the recorded host and kernel, run parameters, layout bindings, phase plans' inputs (except
their label, chains, trainer and throughput records), the content pins of the files those name, and the arm files
(except their trainer and tool pins); only the code (the trainer and the W5 tools) may differ, and the records of
one side ran the same code. Each retained phase plan may occur in only one record, so copied records cannot supply
extra independent samples. Otherwise it stops. Every chain's identity rows must equal the first baseline's at the
same phase and slot; a candidate that differs fails the report and is not compared for speed. A passing report
gives, for the full-layout phase, each record's total and per-arm durable updates/hour and CPU-seconds per update,
the medians, the ranges and the candidate/baseline median ratio. It calls a metric higher or lower only when the
two sides' ranges separate, their medians differ by more than the larger range, and finite, nonoverlapping run
intervals form complete ABBA or BAAB blocks in start-time order. It reports the chance that noise alone separates
them that completely (2 / C(n_b + n_c, n_b): one ABBA leaves 1/3) only for those schedules. Other schedules keep
the descriptive statistics, with an inconclusive verdict or too few samples. A W5 tools difference counts in the
rates too (e.g. a driver that resumes sooner after a guard wait), so a faster candidate is an end-to-end result,
not by itself evidence of a faster trainer.
"""
import argparse
import copy
import gzip
import hashlib
import json
import math
import os
import re
import shutil
import signal
import stat
import statistics
import subprocess
import sys
import tempfile
import time
from hashlib import sha256
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / 'ex1'))
import pgrow  # noqa: E402
import qual  # noqa: E402
import retention  # noqa: E402
import w5box  # noqa: E402
import replay_sample  # noqa: E402
import xact  # noqa: E402

INPUTS_SCHEMA = 'w5-chains-inputs/v1'
PLAN_SCHEMA = 'w5-chains-plan/v1'
ARM_SCHEMA = 'w5-arm/v1'
END_SCHEMA = 'w5-chain-end/v1'
PAIR_SCHEMA = 'w5-pair/v1'
SEGCHECK_SCHEMA = 'w5-segcheck/v1'
COMMIT_SCHEMA = 'w5-segment-commit/v1'
CARRY_SCHEMA = 'w5-chain-carry/v1'
COMMIT_LOG = 'durable.jsonl'  # chains/<name>/durable.jsonl: the driver's committed boundaries (module docstring)
ARMS = {'C': ('C', 'C'), 'X8': ('X', 'X'), 'XS': ('X', 'X'), 'F': ('C', None),
        'CS': ('C', 'C'), 'CP': ('C', 'C'), 'CG': ('C', 'C'), 'CH': ('C', 'C'),
        'FBA': ('C', 'C'), 'FBB': ('C', 'C')}  # recipe, retention arm
# CS, CP, CG, CH, FBA and FBB: further C-recipe arms of an independent Stage 0 plan (own parent and base; e.g. an S
# parent, a pool base, a fork's parent and a regrouped base). CG (P-grow, pgrow.py) also plays its own checkpoint
# ladder in the base's fixed-parent share. FBA and FBB are two arms that differ only in their base (e.g. two learning
# rates).
EXTRA_C = ('CS', 'CP', 'CG', 'CH', 'FBA', 'FBB')
LADDER_ARMS = ('CG', 'CH')  # CH: a second P-grow arm, so one plan can hold two parents (e.g. two fresh lineages)
MEASURED = ('C', 'X8', 'XS') + EXTRA_C
STAGES = ('0', '1a', '1b')
SEGMENT_UPDATES = {'C': 256, 'X8': 16, 'XS': 16, 'F': 64, 'CS': 256, 'CP': 256, 'CG': 256, 'CH': 256, 'FBA': 256,
                   'FBB': 256}
# A scratch chain keeps full states at its segment ends only, so its segment length divides the 4,096-update ladder
# stride and either divides retention's 64-update full-state stride or is a multiple of it. A length below 64 (32 for
# a 60-game update; 16, 8 or 4 for 120, 240 or 480 games, which keep a segment config under the trainer's 16 MiB cap)
# then has every state retention keeps at a segment end, as a plain chain of that length has; its other ends are
# pruned like any other non-full state, only once their segment and the next are complete.
HOT_CAP_BYTES = 60 * 10**9
BYTE_CAP = 560 * 10**9
HOLD_DAYS = 7
C_WALL = retention.HORIZON
LOOK_FRACTION = 0.5
GUARD_MAX_AGE = 900.0
GUARD_WAIT = 1800.0
GUARD_POLL = 30.0
GUARD_CEILING_POLL = 1.0  # FAST_GUARD_WAITS: the driver's poll while a fresh ok verdict refuses it only at its ceiling
GUARD_SEGMENTS = 4
END_KILL_GRACE = 30.0
FILL_START_GRACE = 60.0
TRAINER_POLL = 1.0
SUPERVISE_EVERY = 60.0
SUPERVISE_FLOOR = 2.0  # FAST_GUARD_WAITS: least sleep between two `supervise --loop` cycles (an early wake never spins)
SUPERVISE_WAKE_POLL = 1.0  # FAST_GUARD_WAITS: how often a `supervise --loop` sleep reads the admission counts
# The faster guard waits (module docstring, "Cadences") only where no reader is refused while a file is replaced.
FAST_GUARD_WAITS = os.name != 'nt'
REPLAY_START_GRACE = 120.0
EXIT_STOP, EXIT_ROOM, EXIT_FAILED = 5, 7, 8
FAILED_ENDS = ('chain-failure', 'operator')  # END reasons whose recorded last valid boundary is the endpoint
PAIR_ONLY_KEYS = {'ex1', 'preparation_workers', 'output_directory', 'chain_ledger', 'collection_workers',
                  'record_envelope', 'verified_reads'}
RECORD_ENVELOPES = ('zstd1',)  # mtg-kernel record_envelope_v1
VERIFIED_READS = ('resident',)  # mtg-kernel verified_bytes_cache_v1 resident reads
INPUT_CONTRACTS = ('no-state-digest-v1', 'no-digests-v1')  # mtg-kernel no_state_digest_v1
INPUT_CONTRACT_IMPORT_SCHEMA = 'mtg-kernel-no-state-digest-import/v1'
INPUT_CONTRACT_CONVERSION_SCHEMA = 'mtg-kernel-no-state-digest-conversion/v1'
INITIAL_SEGMENT_START = 'segment-start'  # arm key initial_opponent: the base's `initial` kind is the segment start
TOOL_FILES = {'chains.py': HERE / 'chains.py', 'retention.py': HERE / 'retention.py', 'xact.py': HERE / 'xact.py',
              'replay_sample.py': HERE / 'replay_sample.py', 'pgrow.py': HERE / 'pgrow.py',
              'w5box.py': HERE / 'w5box.py', 'qual.py': HERE.parent / 'ex1' / 'qual.py',
              'target_ref.py': HERE.parent / 'ex1' / 'target_ref.py'}
NAME = re.compile(r'[a-z0-9][a-z0-9-]{0,31}')


class Stop(Exception):
    """A refusal or a stop the caller reports."""


def require(ok, message):
    if not ok:
        raise Stop(message)


# ---------------------------------------------------------------- files

def read(path):
    return json.loads(Path(path).read_text(encoding='utf-8'))


def write(path, doc, *, encode=None):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f'{path.name}.{os.getpid()}.{time.time_ns()}.tmp')
    with open(tmp, 'w', encoding='utf-8', newline='\n') as f:
        f.write((encode(doc) if encode else json.dumps(doc, indent=1, sort_keys=True)) + '\n')
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)


def write_once(path, doc):
    """Creates `path` only if it does not exist (a hard link of a complete temporary file); False if it did."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f'{path.name}.{os.getpid()}.{time.time_ns()}.tmp')
    tmp.write_text(json.dumps(doc, indent=1, sort_keys=True) + '\n', encoding='utf-8', newline='\n')
    try:
        os.link(tmp, path)
    except FileExistsError:
        return False
    finally:
        tmp.unlink()
    return True


def sha(path):
    return retention.sha(path)


def pin(path):
    return {'path': Path(path).as_posix(), 'sha256': sha(path)}


def check_pin(p, what):
    require(p is not None and Path(p['path']).exists() and sha(p['path']) == p['sha256'],
            f'{what} differs from its pin ({None if p is None else p["path"]})')


def check_input_contract_source(source, expected_contract, what):
    """Verifies a net-8 model source carries a pinned no-state-digest / no-digests import and conversion matching
    `expected_contract` (mtg-kernel no_state_digest_v1)."""
    require(isinstance(source, dict), f'{what}: missing model source')
    require(source.get('s_learner') is None and source.get('w_learner') is None,
            f'{what}: input_contract {expected_contract!r} is net-8 only (no s_learner or w_learner)')
    play_import_pin = source.get('play_import')
    check_pin(play_import_pin, f'{what} play_import')
    play_import = read(play_import_pin['path'])
    require(isinstance(play_import, dict) and play_import.get('schema') == INPUT_CONTRACT_IMPORT_SCHEMA,
            f'{what}: play_import is not a {INPUT_CONTRACT_IMPORT_SCHEMA} document')
    conv_pin = play_import.get('conversion')
    check_pin(conv_pin, f'{what} conversion')
    conv = read(conv_pin['path'])
    require(isinstance(conv, dict) and conv.get('schema') == INPUT_CONTRACT_CONVERSION_SCHEMA,
            f'{what}: conversion is not a {INPUT_CONTRACT_CONVERSION_SCHEMA} document')
    require(conv.get('contract') == expected_contract,
            f'{what}: conversion contract is {conv.get("contract")!r}, expected {expected_contract!r}')
    require(conv.get('base_play_import') == play_import.get('base_play_import'),
            f'{what}: conversion base_play_import differs from import')
    return conv_pin


def log(root, **row):
    row['unix'] = round(time.time(), 3)
    path = Path(root) / 'LOG.jsonl'
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, 'a', encoding='utf-8', newline='\n') as f:
        f.write(json.dumps(row, sort_keys=True) + '\n')


def exe(path):
    return [sys.executable, path] if str(path).endswith('.py') else [str(path)]  # .py: test stand-ins only


def lock(path):
    """An exclusive OS lock held by the returned handle (as tools/ex1/stagef.py); None if another holder has it."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    f = open(path, 'a+b')
    try:
        if os.name == 'nt':
            import msvcrt
            f.seek(0)
            msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        f.close()
        return None
    return f


def unlock(f):
    try:
        if os.name == 'nt':
            import msvcrt
            f.seek(0)
            msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            import fcntl
            fcntl.flock(f.fileno(), fcntl.LOCK_UN)
    finally:
        f.close()


def is_link(path):
    p = Path(path)
    return p.is_symlink() or (hasattr(p, 'is_junction') and p.is_junction())


def tools_shas(monitor=False):
    """The pinned tool files' hashes; an arm with `mull_monitor` also pins mull_monitor.py (which only it loads)."""
    shas = {name: sha(path) for name, path in TOOL_FILES.items()}
    if monitor:
        shas['mull_monitor.py'] = sha(HERE / 'mull_monitor.py')
    return shas


def monitor_module():
    """tools/w5/mull_monitor.py, imported only by an arm that asks for it (an arm without it never loads the file,
    which its pins do not cover)."""
    import mull_monitor
    return mull_monitor


# ---------------------------------------------------------------- segments (as tools/ex1/stagef.py)

def completed(native):
    return len(list(Path(native, 'iterations').glob('*/complete.json')))


def attempt_dir(iteration, complete):
    return iteration / [p for p in re.split(r'[\\/]', complete['update']['path']) if p.startswith('attempt-')][0]


def next_source(native):
    """The source the update after this run's last one reads: its last source with the checkpoint replaced by its
    last output checkpoint (checked against the pinned hash)."""
    its = sorted(p for p in (Path(native) / 'iterations').iterdir() if (p / 'complete.json').exists())
    require(its, f'{native} has no completed iteration')
    last = its[-1]
    complete = read(last / 'complete.json')
    checkpoint = attempt_dir(last, complete) / 'update' / 'checkpoint.json'
    digest = complete['output_identity']['checkpoint_sha256']
    require(checkpoint.exists() and sha(checkpoint) == digest, f'{checkpoint} is missing or differs from its pin')
    source = copy.deepcopy(complete['source'])
    source['checkpoint'] = {'path': checkpoint.as_posix(), 'sha256': digest}
    return source


def lagged(iteration):
    """Whether an iteration's receipt names a `collection_policy_lag_v1` behaviour (mtg-kernel
    docs/design/collection_policy_lag_v1.md): each batch after a chain's first is played on the state before its
    update's input."""
    return bool(read(Path(iteration) / 'complete.json').get('collection_policy_lag_v1'))


def next_carry(native):
    """The `collection_policy_lag_v1` carry of the run after this one: the source this run's last update started
    from, as its receipt records it (the update input its output checkpoint names), with every file it pins
    checked; None for a run without the lag. The next run's first batch is played on it; a lag-1 continuation
    without it would start a fork."""
    its = sorted(p for p in (Path(native) / 'iterations').iterdir() if (p / 'complete.json').exists())
    require(its, f'{native} has no completed iteration')
    complete = read(its[-1] / 'complete.json')
    if not complete.get('collection_policy_lag_v1'):
        return None
    carry = copy.deepcopy(complete['source'])
    for p in (carry.get('checkpoint'), (carry.get('s_learner') or {}).get('initial')):
        require(p is None or (Path(p['path']).exists() and sha(p['path']) == p['sha256']),
                f'the lag carry after {native} ({p and p["path"]}) is missing or differs from its pin')
    return carry


# ---------------------------------------------------------------- carried continuations
#
# A carried chain continues another C chain of the same recipe (only the trainer build may differ) under a new name
# and root, keeping its global update numbering, seed root and wall: its first segment is the segment the old chain
# would have run next from a persisted boundary B (offset B; source the old chain's next source, its checkpoint
# copied by content), so every episode id, deal seed, seat and opponent is the old chain's, and with a bit-identical
# trainer every after-state is too. The record (`chains.py carry`, schema w5-chain-carry/v1) is named in the plan
# inputs (`chains.<name>.carry`) and copied into the manifest (`carry`); segment s of a carried manifest covers
# global updates [B + s L, B + (s + 1) L). A manifest without it starts at boundary 0 as before.

def carry_start(man):
    """The boundary a chain's first segment starts from: a carried chain's B, else 0 (its parent)."""
    return (man.get('carry') or {}).get('boundary', 0)


def carry_source(man):
    """The first segment's source: a carried chain's recorded source, else None (the arm's parent)."""
    carry = man.get('carry')
    return copy.deepcopy(carry['source']) if carry else None


def wall_origin(man):
    """What the C wall counts from: the carried chain's first start (the wall it continues), else this one's."""
    carry = man.get('carry')
    return carry['launched_unix'] if carry else man['launched_unix']


def make_carry(manifest_path, boundary, objects, out):
    """The carry record of the C chain at `manifest_path` at its persisted boundary `boundary` (a segment end).
    Reads that chain only; writes the record and the boundary's checkpoint copy (`objects/<sha256>.json`)."""
    manifest_path = Path(manifest_path).resolve()  # canonical: restarts read it from any working directory
    man = read(manifest_path)
    require(man.get('schema') == 'w5-chain/v1' and man.get('arm') == 'C', 'not a C chain manifest')
    require(man.get('carry') is None, 'the chain is itself carried; carry from the chain it continues')
    require(man.get('pair') is None, 'a paired chain is not carried (its pair finalization prunes its states)')
    old_root, old_scratch = old_trees(manifest_path)  # <root>/chains/<name>/chain.json, and its scratch root
    copy_dir, out_path = Path(objects).resolve(), Path(out).resolve()
    for tree in [old_root.resolve()] + ([old_scratch.resolve()] if old_scratch else []):
        for dest in (copy_dir, out_path):
            require(dest != tree and tree not in dest.parents,
                    f'{dest} is inside {tree}, a tree of the carried chain: carry writes only outside it')
    require(out_path.parent != copy_dir or not out_path.name.endswith('.json') or len(out_path.stem) != 64,
            'the record would share the name space of the checkpoint copies')
    require(man['launched_unix'] is not None, 'the chain has not started')
    length = man['recipe']['segment_updates']
    require(type(boundary) is int and boundary > 0 and boundary % length == 0,
            f'boundary must be a positive multiple of the segment length {length}')
    seg = next((s for s in man['segments'] if s['offset'] + s['updates'] == boundary), None)
    require(seg is not None, f'no segment of the manifest ends at {boundary}')
    root = Path(seg['root'])
    require(root.resolve().parent == manifest_path.parent,
            f'{root} is not in the chain directory {manifest_path.parent} (a copied manifest is not carried)')
    for key in ('ladder', 'keep_offset', 'initial_opponent'):
        require(man['recipe'].get(key) is None, f'a recipe with {key} counts from its own start; it is not carried')
    require(not man['seed_root'].startswith(('w5/chain', 'w5/filler')) and man['seed_root'] != 'w5/0b',
            'a Stage 1 or 0b chain is not carried')
    require(not mounted(root) and (root / 'completion.json').exists() and completed(root) == seg['updates'],
            f'{root} is not a complete persisted segment')
    last = root / 'iterations' / f'{seg["updates"] - 1:06d}'
    complete = read(last / 'complete.json')
    require(not complete.get('collection_policy_lag_v1'),
            'a collection_policy_lag_v1 chain is not carried: its next segment also plays on the state before B, '
            'which the carry does not copy')
    update_path = attempt_dir(last, complete) / 'update' / 'update.json'
    require(sha(update_path) == complete['update']['sha256'], f'{update_path} differs from its receipt pin')
    update = read(update_path)
    require(retention.state_pin(update) is None,
            'only single-file (net-8) states are carried: this state has a container the carry does not copy')
    end_path = Path(manifest_path).parent / 'END.json'
    if end_path.exists():
        last_valid = read(end_path).get('last_valid_boundary')
        require(last_valid is not None and last_valid >= boundary,
                f'the chain ended at {last_valid}, before {boundary}: that boundary is not valid')
    source = next_source(root)
    digest = source['checkpoint']['sha256']
    require(update['checkpoint']['sha256'] == digest, 'the update receipt names another checkpoint')
    copy_path = copy_dir / f'{digest}.json'  # absolute: a relative path would break after a restart elsewhere
    if not (copy_path.exists() and not copy_path.is_symlink() and sha(copy_path) == digest):
        durable_dirs(copy_dir)
        fd, tmp = tempfile.mkstemp(prefix=f'.{digest}.', suffix='.tmp', dir=copy_dir)  # O_EXCL: never an old name
        try:
            with os.fdopen(fd, 'wb') as f, open(source['checkpoint']['path'], 'rb') as src:
                shutil.copyfileobj(src, f, 1 << 22)
                f.flush()
                os.fsync(f.fileno())
            require(sha(tmp) == digest, f'{tmp} differs from the checkpoint it copies')
            os.replace(tmp, copy_path)
        finally:
            if os.path.exists(tmp):
                os.unlink(tmp)
    if os.name != 'nt':  # directory fsync is a POSIX operation
        fsync_path(copy_path.parent)  # the copy's name is durable before any record names it
    require(sha(copy_path) == digest, f'{copy_path} differs from the checkpoint it copies')
    origin = source['checkpoint']['path']
    source['checkpoint'] = {'path': copy_path.as_posix(), 'sha256': digest}
    doc = {'schema': CARRY_SCHEMA, 'boundary': boundary, 'seed_root': man['seed_root'],
           'launched_unix': man['launched_unix'], 'recipe': man['recipe'], 'source': source,
           'after_state_sha256': update['after_state_sha256'],
           'ledger_usec': (complete.get('chain_ledger') or {}).get('usec'),
           'from': {'chain': man['chain'], 'manifest': pin(manifest_path), 'segment_root': root.resolve().as_posix(),
                    'checkpoint': origin, 'end': pin(end_path) if end_path.exists() else None}}
    durable_dirs(out_path.parent)
    write(out_path, doc)
    if os.name != 'nt':
        fsync_path(out_path.parent)
    return doc


def durable_dirs(path):
    """Creates `path` and any missing ancestors, each new directory entry made durable in its parent (POSIX)."""
    path, made = Path(path), []
    for d in [path] + list(path.parents):
        if d.exists():
            break
        made.append(d)
    path.mkdir(parents=True, exist_ok=True)
    if os.name != 'nt':
        for d in made:
            fsync_path(d)
            fsync_path(d.parent)


def disjoint(a, b):
    a, b = Path(a).resolve(), Path(b).resolve()
    return a != b and a not in b.parents and b not in a.parents


def old_trees(manifest_path):
    """The carried chain's W5 root and its scratch root (None without one), read from its manifest and its pinned
    arm file (the pin is checked): the trees no carry write and no continuation tree may touch. Refuses (Stop) when
    they cannot be established."""
    try:
        return old_trees_read(manifest_path)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        raise Stop(f'the carried chain\'s trees cannot be established from {manifest_path} ({exc})') from exc


def linked_file(path, siblings=()):
    """A regular file with more than one hard link (False when absent), unless every extra link is a `write_once`
    temporary beside it (`<name>.<pid>.<ns>.tmp`, the same inode: a publication in progress, or one a crash left)."""
    try:
        st = os.lstat(path)
    except FileNotFoundError:
        return False
    if not stat.S_ISREG(st.st_mode) or st.st_nlink == 1:
        return False
    name = os.path.basename(path)
    temps = 0
    for s in siblings:
        if s.startswith(name + '.') and s.endswith('.tmp'):
            try:
                t = os.lstat(os.path.join(os.path.dirname(path), s))
            except FileNotFoundError:
                continue
            temps += (t.st_dev, t.st_ino) == (st.st_dev, st.st_ino)
    # against the first and the last count: a temporary removed meanwhile can only make this refuse (the caller looks
    # again with a fresh listing), and one added meanwhile cannot hide an outside link
    try:
        last = os.lstat(path).st_nlink
    except FileNotFoundError:
        last = 0
    return st.st_nlink > 1 + temps or last > 1 + temps


def carried_trees_unlinked(root, name):
    """A carried chain's W5 root has a canonical path and no link anywhere in it: plan, state (instance logs and
    locks), retention logs, segment configs, records and logs alike. Segment directories (`chains/<any>/seg-*`)
    are skipped here: the segment checks, the index and retention check them."""
    cdir = chain_dir(root, name)
    for d in (Path(root), cdir):
        absolute = os.path.abspath(d)
        require(not d.is_symlink() and os.path.realpath(absolute) == absolute,
                f'{name}: {d} is a link or lies under one')
    chains_abs = os.path.abspath(Path(root) / 'chains')
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        for entry in dirnames + filenames:
            require(not os.path.islink(os.path.join(dirpath, entry)),
                    f'{name}: {os.path.join(dirpath, entry)} is a link in a carried chain\'s tree')
        for entry in filenames:  # no hard link either: an append (LOG.jsonl, an index) would modify the other file
            if entry.endswith('.tmp'):
                continue  # write_once's temporary: accounted for beside its destination
            path = os.path.join(dirpath, entry)
            require(not (linked_file(path, filenames) and linked_file(path, os.listdir(dirpath))),  # fresh look: a
                    # temporary removed between the listing and the check
                    f'{name}: {path} has more than one hard link in a carried chain\'s tree')
        if os.path.dirname(os.path.abspath(dirpath)) == chains_abs:
            dirnames[:] = [d for d in dirnames if not retention.SEGMENT_DIR.fullmatch(d)]


def carried_plan_ok(plan):
    """Every carried chain of the plan: its tree checked (`carried_chain_dir_ok`). A no-op for a plan without carry."""
    for n in sorted(plan['chains']):
        carried_chain_dir_ok(plan, Path(plan['root']), n)


def carried_tree_still_ok(plan):
    """`carried_plan_ok` that reports instead of raising: False (reason on stderr) when a carried tree now holds a
    link; True for an ordinary plan."""
    try:
        carried_plan_ok(plan)
        return True
    except Stop as exc:
        print(f'stop: {exc}', file=sys.stderr, flush=True)
        return False


def guarded(man):
    """A carried chain, or an ordinary chain whose manifest names `guards`: its tree, segments and retention are
    under the link and containment checks (retention.guarded)."""
    return retention.guarded(man)


def guarded_entry(entry):
    """A plan chain entry whose chain is guarded (it names `carry` or `guards`)."""
    return bool((entry or {}).get('carry') or (entry or {}).get('guards'))


def carried_tree_held(man, root, name):
    """True unless `name` is carried and its W5 root now holds a link: then the reason goes to stderr only (the
    tree's own logs are suspect) and the caller stops without another write."""
    if not guarded(man):
        return True
    try:
        carried_trees_unlinked(root, name)
        return True
    except Stop as exc:
        print(f'stop: {exc}', file=sys.stderr, flush=True)
        return False


def carried_chain_dir_ok(plan, root, name):
    """A carried chain of a plan (its plan entry names `carry`): its chain directory is a real directory with no link
    in its path, and its manifest is that chain's carried manifest, before anything reads, indexes, ends or cleans
    it. Ordinary chains: nothing is checked."""
    entry = plan['chains'].get(name) or {}
    if not guarded_entry(entry):
        return
    cdir = chain_dir(root, name)
    carried_trees_unlinked(root, name)
    man = read(cdir / 'chain.json')
    require(man.get('chain') == name and (isinstance(man.get('carry'), dict) if entry.get('carry')
                                          else man.get('guards') is True),
            f'{name}: {cdir / "chain.json"} is not this {"carried" if entry.get("carry") else "guarded"} '
            f'chain\'s manifest')
    arm_file = ((plan.get('arms') or {}).get(entry.get('arm')) or {}).get('file') or {}
    if arm_file.get('path'):  # its scratch root and scratch directory: canonical, apart, and with no link inside
        scratch_root = read(arm_file['path']).get('scratch_root')
        if man.get('carry'):
            carried_dirs_apart(man['carry'], name, root, scratch_root)
        elif scratch_root:
            absolute = os.path.abspath(scratch_root)
            require(os.path.realpath(absolute) == absolute and '..' not in Path(scratch_root).parts,
                    f'{name}: {scratch_root} must be a canonical path with no link in it')
        if scratch_root and Path(scratch_root).is_dir():
            for dirpath, dirnames, filenames in os.walk(scratch_root, followlinks=False):
                for entry in dirnames + filenames:
                    require(not os.path.islink(os.path.join(dirpath, entry)),
                            f'{name}: {os.path.join(dirpath, entry)} is a link in a carried plan\'s scratch root')


def old_trees_read(manifest_path):
    man_path = Path(manifest_path)
    require(man_path.is_absolute() and man_path == man_path.resolve() and man_path.name == 'chain.json'
            and man_path.parent.parent.name == 'chains',
            f'{man_path}: not a canonical <root>/chains/<chain>/chain.json path')
    man = read(man_path)  # an unreadable manifest refuses (raises) rather than dropping the protection
    require(man_path.parent.name == man.get('chain'), f'{man_path}: the manifest names chain {man.get("chain")}')
    require(man.get('pair') is None, f'{man_path}: a paired chain is not carried (its pair finalization prunes its states)')
    require(isinstance(man.get('arm_file'), dict), f'{man_path}: no pinned arm file, so its scratch root is unknown')
    check_pin(man['arm_file'], f'the arm file of {man_path}')
    old_arm = read(man['arm_file']['path'])
    old_root = man_path.parent.parent.parent
    require(Path(old_arm['root']).resolve() == old_root,
            f'{man_path}: its arm names root {old_arm["root"]}, not {old_root} (a copied or linked manifest)')
    old_scratch = old_arm.get('scratch_root')
    return old_root, (Path(old_scratch) if old_scratch else None)


def check_carry_roots(doc, name, root, scratch_root=None):
    """The new root and its scratch root are disjoint from the carried chain's root and from its scratch root:
    neither is the other or inside it, so no write, scratch reset or persist of the continuation can reach a file
    of the old chain."""
    require(isinstance(doc, dict) and doc.get('schema') == CARRY_SCHEMA, f'{name}: not a {CARRY_SCHEMA} record')
    try:
        old_root, old_scratch = old_trees(doc['from']['manifest']['path'])
    except (OSError, ValueError, KeyError, TypeError) as exc:
        raise Stop(f'{name}: the carried chain\'s trees cannot be established ({exc})') from exc
    mine = [Path(root)] + ([Path(scratch_root)] if scratch_root else [])
    theirs = [old_root] + ([old_scratch] if old_scratch else [])
    for m in mine:
        for t in theirs:
            require(disjoint(m, t), f'{name}: {m} is not apart from the carried chain\'s {t} (a new root and scratch '
                                    'root, neither inside the other)')


def carried_dirs_apart(doc, name, root, scratch_root=None):
    """The carried chain's own directory (<root>/chains/<name>) and scratch directory (<scratch_root>/<name>),
    resolved through any symlink, stay inside their roots and apart from the old chain's trees: a link placed below
    a new root cannot lead a scratch reset, persist or cleanup into the old chain."""
    old_root, old_scratch = old_trees(doc['from']['manifest']['path'])
    theirs = [old_root] + ([old_scratch] if old_scratch else [])
    pairs = [(Path(root), Path(root) / 'chains' / name)] + \
        ([(Path(scratch_root), Path(scratch_root) / name)] if scratch_root else [])
    for top, d in pairs:
        real = d.resolve()
        absolute = os.path.abspath(d)
        require('..' not in Path(top).parts and '..' not in d.parts,
                f'{name}: {top} and {d} must have no ".." component')
        require(Path(top).is_absolute() and os.path.realpath(top) == os.path.abspath(top)
                and not d.is_symlink() and os.path.realpath(absolute) == absolute,
                f'{name}: {top} and {d} must be canonical paths with no link in them (resolves to {real})')
        require(Path(top).resolve() in real.parents, f'{name}: {d} resolves to {real}, outside {top}')
        for t in theirs:
            require(disjoint(real, t), f'{name}: {d} resolves to {real}, not apart from the carried chain\'s {t}')


def carried_segment_ok(man, arm, cdir, native):
    """A carried chain's concrete segment directory and its scratch directory are real directories (no link) in
    their own parents, apart from the old chain's trees, before anything mounts, settles, quarantines, persists or
    deletes them. Ordinary chains: nothing is checked."""
    if not guarded(man):
        return
    carry = man.get('carry')
    cdir, native = Path(cdir), Path(native)
    old_root, old_scratch = None, None
    if carry:
        carried_dirs_apart(carry, cdir.name, cdir.parent.parent, arm.get('scratch_root'))
        old_root, old_scratch = old_trees(carry['from']['manifest']['path'])
    targets = [(native, cdir), (cdir / f'.{native.name}.persist', cdir)]
    if arm.get('scratch_root'):
        targets.append((scratch_dir(arm, cdir, native), Path(arm['scratch_root']) / cdir.name))
    for d, parent in targets:
        require(not d.is_symlink() and d.resolve().parent == parent.resolve(),
                f'{cdir.name}: {d} is a link or resolves outside {parent}')
        for p in (d, parent):  # no link in any component of the path either (a linked ancestor moves both)
            absolute = os.path.abspath(p)
            require(os.path.realpath(absolute) == absolute and '..' not in Path(p).parts,
                    f'{cdir.name}: {p} has a link or ".." in its path')
        if d.is_dir():  # nothing below it may be a link either (quarantine, settle and persist walk it)
            for dirpath, dirnames, filenames in os.walk(d, followlinks=False):
                for entry in dirnames + filenames:
                    require(not os.path.islink(os.path.join(dirpath, entry)),
                            f'{cdir.name}: {os.path.join(dirpath, entry)} is a link inside a carried segment')
        for t in ([old_root] if old_root else []) + ([old_scratch] if old_scratch else []):
            require(disjoint(d.resolve(), t), f'{cdir.name}: {d} reaches the carried chain\'s {t}')


def check_carry(doc, name, seed_root, arm, new=True):
    """A plan's carried chain: the record is well formed, its seed root is the chain's, its recipe is the arm's except
    the trainer build, its checkpoint copy is intact, and the wall it continues has not passed."""
    require(doc.get('schema') == CARRY_SCHEMA, f'{name}: not a {CARRY_SCHEMA} record')
    require(doc['seed_root'] == seed_root, f'{name}: the carried chain has seed root {doc["seed_root"]}')
    require(arm['recipe'] == 'C' and arm['arm'] != 'F', f'{name}: only a C-recipe chain is carried')
    for key in ('ladder', 'keep_offset', 'initial_opponent'):
        require(arm.get(key) is None, f'{name}: an arm with {key} counts from its own start; it is not carried')
    length = arm['segment_updates']
    require(type(doc['boundary']) is int and doc['boundary'] > 0 and doc['boundary'] % length == 0,
            f'{name}: the carried boundary is not a segment end of this arm')
    mine = recipe_identity(arm)
    diff = sorted(k for k in set(mine) | set(doc['recipe'])
                  if k != 'trainer_sha256' and mine.get(k) != doc['recipe'].get(k))
    require(not diff, f'{name}: the arm changes the carried recipe in {diff}')
    old_cdir = Path(doc['from']['manifest']['path']).parent
    old_root = old_cdir.parent.parent
    require(Path(doc['from']['manifest']['path']).is_absolute(), f'{name}: the carried manifest path is not absolute')
    require(doc['from']['chain'] == old_cdir.name, f'{name}: the record names chain {doc["from"]["chain"]}, '
            f'its manifest is {old_cdir.name}\'s')
    require(name != doc['from']['chain'], f'{name}: a carried chain takes a new name')
    check_carry_roots(doc, name, Path(arm['root']), arm.get('scratch_root'))
    carried_dirs_apart(doc, name, Path(arm['root']), arm.get('scratch_root'))
    ck = Path(doc['source']['checkpoint']['path'])
    _, old_scratch = old_trees(doc['from']['manifest']['path'])
    keep_out = [old_root.resolve(), Path(arm['root']).resolve()] + \
        ([Path(arm['scratch_root']).resolve()] if arm.get('scratch_root') else []) + \
        ([old_scratch.resolve()] if old_scratch else [])
    require(ck.is_absolute() and not any(k == ck.resolve() or k in ck.resolve().parents for k in keep_out),
            f'{name}: the carried checkpoint must be an absolute path outside the old root, the new root and the '
            'scratch roots (their cleanup moves or deletes files)')
    require(doc['source'].get('s_learner') is None and doc['source'].get('w_learner') is None,
            f'{name}: only single-file (net-8) sources are carried')
    check_pin(doc['source']['checkpoint'], f'{name} carried checkpoint')
    end = Path(doc['from']['manifest']['path']).parent / 'END.json'
    if end.exists():
        last_valid = read(end).get('last_valid_boundary')
        require(last_valid is not None and last_valid >= doc['boundary'],
                f'{name}: the carried chain ended at {last_valid}, before the carried boundary {doc["boundary"]}')
    if new:  # a first plan; a re-plan of an existing manifest (for example after a tools fix) is not refused here
        require(doc['launched_unix'] + arm['c_wall_seconds'] > time.time(), f'{name}: the carried wall has passed')


def carried_from_stopped(man):
    """A carried chain may run only while the chain it continues is held: that chain has END or STOP (its own, or
    its root's), and no open w5box instance (its trainer has exited). Reads the old chain only. None if the chain is
    not carried or the old chain is held, else the reason it is not."""
    carry = man.get('carry')
    if not carry:
        return None
    old_cdir = Path(carry['from']['manifest']['path']).parent
    old_root, old_name = old_cdir.parent.parent, old_cdir.name
    if not ((old_cdir / 'END.json').exists() or stopped(old_root, old_cdir)):
        return f'the carried chain {old_name} has neither END nor STOP: it may still run'
    if (old_cdir / 'END.json').exists():
        last_valid = read(old_cdir / 'END.json').get('last_valid_boundary')
        if last_valid is None or last_valid < carry['boundary']:
            return f'the carried chain {old_name} ended at {last_valid}, before the carried boundary {carry["boundary"]}'
    if live(old_root, old_name):
        return f'the carried chain {old_name} still has an open instance (its trainer has not exited)'
    return None


# ---------------------------------------------------------------- trainer re-pin
#
# A chain switches to a bit-identical trainer build at a clean segment end without a new chain, root or index
# (collab LANES/lead/repin-20261121/DESIGN.md). Only the trainer pin changes. The order:
#   1. the chain's own STOP holds it at its last persisted boundary E (no driver, no open instance);
#   2. off-box gates in a receipt (`w5-repin-proof/v1`): (a) the new binary replays the segment that ended at E,
#      every row equal to the index; (c) the next segment, built with the driver's own `arm_config`, run by the new
#      and the old binary, every row equal;
#   3. `chains.py repin begin` writes the chain's REPIN-PENDING.json (no driver, run or supervise starts it while
#      it is there);
#   4. `chains.py plan` with the chain's `repin` request (the new trainer in the inputs): the recipe may differ in
#      trainer_sha256 only; the manifest gains one `trainer_history` entry (idempotent on the request id);
#   5. the in-box throughput qualification on the new trainer, the plan again citing its record;
#   6. `chains.py repin end` removes the pending record once the commit and the new pins agree; `repin abort` removes
#      an uncommitted one (the old pins are untouched until step 4). The way back is a re-pin to the old trainer.
REPIN_SCHEMA = 'w5-repin/v1'
REPIN_PROOF_SCHEMA = 'w5-repin-proof/v1'
REPIN_PENDING = 'REPIN-PENDING.json'
# Gate (a) before the hold (collab LANES/speed-lead/repin-downtime/DESIGN-DELTA.md, change 1): a pre-hold receipt
# (`w5-repin-proof-a/v1`) proves gate (a) on a recent completed segment while the chain still trains; the in-hold
# receipt (`w5-repin-proof-c/v1`) proves gate (c) only and cites it; the request names both (`proof`, `proof_a`).
REPIN_PREHOLD_SCHEMA = 'w5-repin-proof-a/v1'
REPIN_PROOF_C_SCHEMA = 'w5-repin-proof-c/v1'
REPIN_PREHOLD_MAX_SEGMENTS = 8  # completed segments after the proven one, at the hold
REPIN_PREHOLD_MAX_SECONDS = 3600.0  # from the pre-hold proof's end to the in-hold proof's start
REPIN_CONFIRM_SCHEMA = 'w5-repin-confirm/v1'
INDEX_TAIL_BYTES = 64 * 2**20


def finite_time(t):
    return isinstance(t, (int, float)) and not isinstance(t, bool) and math.isfinite(t)


def pin_holds(p):
    """A pin whose file exists with that content (no refusal: the caller words it)."""
    try:
        return isinstance(p, dict) and Path(p['path']).is_file() and sha(p['path']) == p['sha256']
    except (OSError, KeyError, TypeError):
        return False


def history_sha256(man):
    return hashlib.sha256(json.dumps(man.get('trainer_history') or [], sort_keys=True).encode()).hexdigest()


def config_bytes(path, tries=3):
    """A segment config's bytes, decompressed (the driver gzips a finished scratch segment's config after its commit:
    the plain file first, then `.gz`, retried so that a gzip landing between the two is read); None if absent."""
    path = Path(path)
    for _ in range(tries):
        for p in (path, path.with_name(path.name + '.gz')):
            try:
                raw = p.read_bytes()
            except FileNotFoundError:
                continue
            return gzip.decompress(raw) if p.name.endswith('.gz') else raw
    return None


def index_rows_tail(index_path, lo, hi):
    """{boundary: after_state_sha256} for lo <= boundary <= hi from the tail of a chain index, read directly (never
    `retention.index`, which takes the index lock and can write)."""
    found = {}
    try:
        with open(index_path, 'rb') as f:
            f.seek(0, 2)
            size = f.tell()
            f.seek(max(0, size - INDEX_TAIL_BYTES))
            lines = f.read().decode('utf-8', 'replace').splitlines()[1 if size > INDEX_TAIL_BYTES else 0:]
    except FileNotFoundError:
        return found
    for line in lines:
        try:
            r = json.loads(line)
        except ValueError:
            continue
        b = r.get('boundary') if isinstance(r, dict) else None
        if isinstance(b, int) and lo <= b <= hi:
            require(found.get(b, r.get('after_state_sha256')) == r.get('after_state_sha256'), f'index rows at {b} disagree')
            found[b] = r.get('after_state_sha256')
    return found


def newest_iteration(native):
    its = sorted(p for p in (Path(native) / 'iterations').iterdir() if (p / 'complete.json').exists())
    require(its, f'{native} has no completed iteration')
    return its[-1]


def repin_pending(cdir):
    path = Path(cdir) / REPIN_PENDING
    return read(path) if path.exists() else None


def durable_entry(path):
    """The directory entry of `path` (written or removed) made durable in its parent (POSIX)."""
    if os.name != 'nt':
        fsync_path(Path(path).parent)


def repin_next_config_sha256(arm, man):
    """The normalised config of the chain's next segment, built exactly as the driver builds it (output directory and
    ledger aside): what the proof's gate (c) ran."""
    segs = man['segments']
    k = len(segs) - 1
    native = Path(segs[k]['root']).parent / f'seg-{k + 1:05d}'
    cfg = arm_config(arm, man['seed_root'], segs[k]['offset'] + segs[k]['updates'], arm['segment_updates'], native,
                     next_source(segs[k]['root']), None, None, next_carry(segs[k]['root']))
    cfg.pop('chain_ledger', None)
    cfg.pop('output_directory', None)
    return hashlib.sha256(json.dumps(cfg, sort_keys=True).encode()).hexdigest(), next_source(segs[k]['root'])


def trainer_of_segment(man, s):
    """The trainer sha256 that local segment s of the chain runs on: the last re-pin entry starting at or before s,
    else the chain's first trainer."""
    sha = man.get('trainer_history_origin') or man['recipe']['trainer_sha256']
    for e in man.get('trainer_history') or []:
        if e['segment'] <= s:
            sha = e['to_sha256']
    return sha


def repin_held(root, name):
    """None when the chain stands held for a re-pin: no END, its own or its root's STOP, no open w5box instance;
    else the reason."""
    cdir = chain_dir(root, name)
    if (cdir / 'END.json').exists():
        return f'{name} has ended'
    if not stopped(root, cdir):
        return f'{name} has no STOP file: it may run'
    if live(root, name):
        return f'{name} still has an open instance (its trainer has not exited)'
    return None


def check_repin_request(req, name, man, to_sha=None, man_path=None, arm=None):
    """A re-pin request against the chain as it stands now: this chain, from its current trainer to another, at its
    last persisted boundary and next segment, with a proof receipt that passed both gates for exactly these two
    binaries, this boundary and this segment."""
    require(req.get('schema') == REPIN_SCHEMA, 'not a w5-repin/v1 request')
    require(req.get('chain') == name, f'the re-pin request names {req.get("chain")}, not {name}')
    require(isinstance(req.get('id'), str) and req['id'], f'{name}: the re-pin request has no id')
    segs = man['segments']
    require(segs, f'{name}: a re-pin needs a started chain')
    require(guarded(man) or req.get('guards') is True,
            f'{name}: a re-pin needs the segment and retention guards: a carried chain, or a request with '
            f'`guards: true` (the plan then names `guards: true` for the chain too)')
    require(req.get('from_sha256') == man['recipe']['trainer_sha256'],
            f'{name}: the request re-pins from {req.get("from_sha256")}, the chain runs {man["recipe"]["trainer_sha256"]}')
    require(req.get('to_sha256') not in (None, req['from_sha256']), f'{name}: the request names no other trainer')
    if to_sha is not None:
        require(req['to_sha256'] == to_sha, f'{name}: the plan trainer is not the request\'s new trainer')
    owed = repin_unconfirmed(man)  # its first segment on the current trainer is not confirmed: only the way back
    require(owed is None or req['to_sha256'] == owed['from_sha256'],
            f'{name}: its first segment on {owed and owed["to_sha256"]} is unconfirmed: only a re-pin back to '
            f'{owed and owed["from_sha256"]} (or repin confirm first)')
    last = Path(segs[-1]['root'])
    require((last / 'completion.json').exists() and not os.path.ismount(last),
            f'{name}: its last segment is not complete and persisted')
    # The re-pin gates replay and run from one state; a collection_policy_lag_v1 chain also needs the state before
    # it (the carry), which the proofs do not name yet: refused rather than proven on the wrong inputs.
    require(not lagged(newest_iteration(last)),
            f'{name}: a collection_policy_lag_v1 chain is not re-pinned by this tool')
    boundary = segs[-1]['offset'] + segs[-1]['updates']
    require(req.get('boundary') == boundary and req.get('segment') == len(segs),
            f'{name}: the request is for boundary {req.get("boundary")}, segment {req.get("segment")}; the chain '
            f'stands at {boundary}, next segment {len(segs)}')
    proof = req.get('proof')
    check_pin(proof, 'the re-pin proof receipt')
    doc = read(proof['path'])
    length = segs[-1]['updates']
    prehold = req.get('proof_a') is not None  # gate (a) before the hold: the in-hold receipt proves gate (c) only
    require(doc.get('schema') == (REPIN_PROOF_C_SCHEMA if prehold else REPIN_PROOF_SCHEMA) and doc.get('pass') is True,
            f'{name}: the proof did not pass')
    require(doc.get('chain') == name and doc.get('boundary') == boundary and doc.get('next_segment') == len(segs)
            and doc.get('old_sha256') == req['from_sha256'] and doc.get('new_sha256') == req['to_sha256'],
            f'{name}: the proof is for another chain, boundary, segment or trainer pair')
    for gate in (('gate_c',) if prehold else ('gate_a', 'gate_c')):
        g = doc.get(gate) or {}
        require(g.get('updates') == length and g.get('equal') == length, f'{name}: proof {gate} is not {length} of {length}')
    require(not doc.get('rehearsal'), f'{name}: a rehearsal receipt authorises nothing')
    if prehold:
        require(man_path is not None, f'{name}: a pre-hold proof is checked against the held manifest')
        mp = Path(man_path).resolve()
        require(doc.get('manifest') == {'path': mp.as_posix(), 'sha256': sha(mp)},
                f'{name}: the proof was made on another manifest, or the chain changed since')
        check_prehold_receipt(req, doc, name, man, mp)
    elif man_path is not None:  # bound to this chain's own manifest, as it stands held, and its next segment
        mp = Path(man_path).resolve()
        require(doc.get('manifest') == {'path': mp.as_posix(), 'sha256': sha(mp)},
                f'{name}: the proof was made on another manifest, or the chain changed since')
        check_pin(doc['gate_a'].get('config'), 'the proof\'s gate (a) config')
        last_cfg = Path(segs[-1]['config']).resolve()
        require(Path(doc['gate_a']['config']['path']).resolve() in (last_cfg, last_cfg.with_name(last_cfg.name + '.gz'))
                and doc['gate_a'].get('segment') == len(segs) - 1, f'{name}: gate (a) replayed another segment')
    if arm is not None:
        config_sha, source = repin_next_config_sha256(arm, man)
        require(doc['gate_c'].get('config_sha256') == config_sha and doc['gate_c'].get('source_checkpoint') ==
                source['checkpoint'], f'{name}: gate (c) ran another configuration or source than the next segment')


def check_prehold_receipt(req, cdoc, name, man, man_path):
    """The pre-hold receipt the request names (`proof_a`) against the held chain (DESIGN-DELTA 1.3, in order): the one
    the in-hold receipt checked; passed; this chain; this trainer pair; the chain unchanged since (arm file, its bytes,
    trainer history, the segment's trainer); the exact segment; fresh (segments and seconds, from recorded times);
    its evidence still retained (the predecessor's actual source, every state part, the config content); gate (a)
    whole; its rows the index's; both proofs on the same tools. Deterministic: no clock, no index lock."""
    require(cdoc.get('gate_a_receipt') == req['proof_a'], f'{name}: the in-hold proof cites another pre-hold proof')
    check_pin(req['proof_a'], 'the pre-hold proof receipt')
    a = read(req['proof_a']['path'])
    require(isinstance(a, dict) and a.get('schema') == REPIN_PREHOLD_SCHEMA and a.get('pass') is True
            and not a.get('rehearsal'), f'{name}: pre-hold proof did not pass')
    require(a.get('chain') == name and a.get('manifest_path') == Path(man_path).as_posix(),
            f'{name}: pre-hold proof is for another chain')
    require(a.get('old_sha256') == req['from_sha256'] and a.get('new_sha256') == req['to_sha256'],
            f'{name}: pre-hold proof is for another trainer pair')
    segs, k = man['segments'], a.get('segment')
    in_range = type(k) is int and 1 <= k <= len(segs) - 1
    require(a.get('arm_file') == man.get('arm_file') and pin_holds(man.get('arm_file'))
            and a.get('trainer_history_sha256') == history_sha256(man)
            and (not in_range or trainer_of_segment(man, k) == req['from_sha256']),
            f'{name}: the chain changed since the pre-hold proof')
    require(in_range and segs[k] == a.get('segment_entry')
            and a.get('boundary') == segs[k]['offset'] + segs[k]['updates'],
            f'{name}: pre-hold proof replayed another segment')
    finished, started = a.get('finished_unix'), cdoc.get('started_unix')
    require(finite_time(finished) and finite_time(started) and started - finished >= 0,
            f'{name}: pre-hold proof times are out of order')
    behind, age = len(segs) - 1 - k, started - finished
    require(behind <= REPIN_PREHOLD_MAX_SEGMENTS,
            f'{name}: pre-hold proof is stale: {behind} completed segments after the proven one, over the bound of '
            f'{REPIN_PREHOLD_MAX_SEGMENTS} (rerun gate (a), or the combined proof in the hold)')
    require(age <= REPIN_PREHOLD_MAX_SECONDS,
            f'{name}: pre-hold proof is stale: {age:.0f} s from its end to the in-hold proof, over the bound of '
            f'{REPIN_PREHOLD_MAX_SECONDS:.0f} s (rerun gate (a), or the combined proof in the hold)')
    lost = f"{name}: the pre-hold proof's source or config is no longer retained"
    try:
        source = next_source(segs[k - 1]['root'])
        required = scratch_kept_pins(newest_iteration(segs[k - 1]['root']))
    except (Stop, OSError, ValueError, KeyError):
        raise Stop(lost)
    require(source['checkpoint'] == a.get('source_checkpoint'), lost)
    parts = a.get('source_parts')
    try:
        named = sorted((Path(p['path']).resolve().as_posix(), p['sha256']) for p in parts)
    except (TypeError, KeyError):
        named = None
    require(named == sorted((Path(p).resolve().as_posix(), d) for p, d in required.items()),
            f'{name}: pre-hold proof does not name every source state part')
    require(all(pin_holds(p) for p in parts), lost)
    data = config_bytes(segs[k]['config'])
    require(data is not None and hashlib.sha256(data).hexdigest() == a.get('config_sha256'), lost)
    length, lo = segs[k]['updates'], segs[k]['offset']
    rows = a.get('rows')
    require(a.get('updates') == length == a.get('equal') and isinstance(rows, list) and len(rows) == length
            and [r.get('boundary') for r in rows] == list(range(lo + 1, lo + length + 1))
            and all(isinstance(r.get('index'), str) and r.get('new') == r['index'] for r in rows)
            and a.get('first_before_equal') is True, f'{name}: pre-hold proof gate (a) is not {length} of {length}')
    index = index_rows_tail(retention.index_path(man_path), lo, lo + length)
    require(all(index.get(r['boundary']) == r['index'] for r in rows)
            and isinstance(a.get('first_before'), str) and index.get(lo) == a['first_before'],
            f'{name}: pre-hold proof rows differ from the index (or its first before-state from the row at {lo})')
    a_tools, c_tools = a.get('tools_chains_sha256'), cdoc.get('tools_chains_sha256')
    require(all(isinstance(digest, str) and re.fullmatch(r'[0-9a-f]{64}', digest)
                for digest in (a_tools, c_tools)), f'{name}: both proofs need a valid tools digest')
    require(a_tools == c_tools, f'{name}: the two proofs ran different tools')


def repin_effective(history):
    """(index, entry) of the switch in force: the last history entry that is not a revert and was not reverted (a
    `repin abort` of a later re-pin puts the earlier one, and any confirmation it still owes, back in force); else
    (None, None)."""
    reverted = set()
    for i in range(len(history) - 1, -1, -1):
        e = history[i]
        if e.get('reverts') is not None:
            reverted.add(e['reverts'])
        elif e['id'] not in reverted:
            return i, e
    return None, None


def repin_requires_confirmation(entry):
    # Older end clients could clear pending without recording the hold on a split-proof switch.
    return entry is not None and (entry.get('proof_a') is not None or entry.get('confirm_required'))


def repin_unconfirmed(man):
    """The effective split-proof or explicitly held switch until its first segment has been confirmed."""
    _, entry = repin_effective(man.get('trainer_history') or [])
    return entry if repin_requires_confirmation(entry) and not entry.get('confirmed') else None


def repin_first_hold(man, cdir):
    """Why the chain holds after its first segment on a new trainer (`repin end --hold-first`), or None: the switch
    in force owes a confirmation and has none, and its first segment is persisted, complete and committed. A segment
    finished in its scratch mount but not persisted or committed does not hold: the driver settles and commits it
    first."""
    entry = repin_unconfirmed(man)
    if entry is None:
        return None
    s, segs = entry['segment'], man['segments']
    count = len(segs) - s
    if count > 1:
        return (f'{man["chain"]}: {count} segments recorded since unconfirmed re-pin {entry["id"]}; '
                'cannot confirm a one-segment hold')
    if len(segs) <= s:
        return None
    root = Path(segs[s]['root'])
    if mounted(root) or not (root / 'completion.json').exists():
        return None
    rows, _ = read_commits(cdir)
    if not any(r.get('event') == 'commit' and r.get('segment') == s for r in rows):
        return None
    return f'{man["chain"]}: the first segment on the new trainer awaits its confirmation (repin confirm)'


def repin_confirm(a, root, cdir, man, history, pending):
    """`repin confirm`: the first segment on the new trainer against gate (c)'s rows; on equality its confirmation is
    pinned in the history entry and the hold ends."""
    require(pending is None, f'{a.chain}: a re-pin is pending (repin end first)')
    at, entry = repin_effective(history)
    require(repin_requires_confirmation(entry), f'{a.chain}: no re-pin awaits a confirmation')
    if entry.get('confirmed'):
        print(json.dumps({'chain': a.chain, 'confirmed': entry['id'], 'again': True}))
        return 0
    require(not live(root, a.chain), f'{a.chain} still has an open instance (its trainer has not exited)')
    hold = repin_first_hold(man, cdir)
    require(hold is not None, f'{a.chain}: its first segment on the new trainer is not persisted and committed yet')
    require(len(man['segments']) == entry['segment'] + 1, hold)
    check_pin(entry['proof'], 'the re-pin proof receipt')
    seg = man['segments'][entry['segment']]
    lo, length = seg['offset'], seg['updates']
    want = {r.get('boundary'): r.get('new') for r in (read(entry['proof']['path']).get('gate_c') or {}).get('rows') or []}
    require(sorted(want) == list(range(lo + 1, lo + length + 1)),
            f'{a.chain}: the proof names no gate (c) rows for the first segment on the new trainer')
    got = index_rows_tail(retention.index_path(cdir / 'chain.json'), lo + 1, lo + length)
    require(len(got) == length, f'{a.chain}: the index lacks rows of the first segment on the new trainer '
                                f'(the supervise loop indexes it)')
    equal = sum(1 for b, v in want.items() if got.get(b) == v)
    require(equal == length, f'{a.chain}: the first segment on the new trainer differs from the proven rows '
                             f'({equal} of {length} equal)')
    path = cdir / f'REPIN-CONFIRM-{entry["id"]}.json'
    write(path, {'schema': REPIN_CONFIRM_SCHEMA, 'chain': a.chain, 'id': entry['id'], 'segment': entry['segment'],
                 'rows': length, 'equal': equal, 'proof': entry['proof'], 'unix': time.time()})
    if os.name != 'nt':
        fsync_path(path)
    durable_entry(path)
    man['trainer_history'] = history[:at] + [dict(entry, confirmed=pin(path))] + history[at + 1:]
    write(cdir / 'chain.json', man)
    durable_entry(cdir / 'chain.json')
    log(root, chain=a.chain, event='repin-confirm', id=entry['id'], rows=length)
    print(json.dumps({'chain': a.chain, 'confirmed': entry['id'], 'rows': length}))
    return 0


def repin_cmd(a):
    plan = load_plan(a.plan, check=False)
    root = Path(plan['root'])
    c = plan['chains'].get(a.chain)
    require(c is not None and c['arm'] != 'F', f'{a.chain} is not a chain of this plan')
    cdir = chain_dir(root, a.chain)
    carried_trees_unlinked(root, a.chain)  # canonical, and no link anywhere in the chain's W5 root
    man = read(cdir / 'chain.json')
    require(man.get('chain') == a.chain, f'{cdir / "chain.json"} is not {a.chain}\'s manifest')
    pending = repin_pending(cdir)
    history = man.get('trainer_history') or []
    if a.step == 'begin':
        require(a.request, 'begin needs --request')
        hold = repin_held(root, a.chain)
        require(hold is None, hold)
        data = Path(a.request).read_bytes()
        req = json.loads(data)
        doc = dict(req, request={'path': Path(a.request).resolve().as_posix(), 'sha256': w5box.sha256_bytes(data)})
        if pending is not None:  # the same transaction again (a rerun): nothing more, whatever its phase
            require(pending == doc, f'{a.chain}: another re-pin is pending ({pending.get("id")})')
            print(json.dumps({'chain': a.chain, 'pending': req['id'], 'again': True}))
            return 0
        if history and history[-1]['id'] == req.get('id'):  # already switched by this request
            print(json.dumps({'chain': a.chain, 'switched': req['id'], 'again': True}))
            return 0
        arm = read(plan['arms'][c['arm']]['file']['path'])
        check_repin_request(req, a.chain, man, man_path=cdir / 'chain.json', arm=arm)
        write(cdir / REPIN_PENDING, doc)
        durable_entry(cdir / REPIN_PENDING)
        log(root, chain=a.chain, event='repin-begin', id=req['id'], boundary=req['boundary'],
            to=req['to_sha256'])
        print(json.dumps({'chain': a.chain, 'pending': req['id'], 'boundary': req['boundary']}))
        return 0
    if a.step == 'confirm':
        return repin_confirm(a, root, cdir, man, history, pending)
    if pending is None and a.step == 'end' and history and history[-1].get('reverts') is None:
        entry = history[-1]
        require(entry.get('proof_a') is None or entry.get('confirm_required') is True or entry.get('confirmed'),
                f'{a.chain}: the completed re-pin {entry["id"]} did not install a first-segment hold')
        print(json.dumps({'chain': a.chain, 'switched': entry['id'], 'again': True}))
        return 0
    require(pending is not None, f'{a.chain}: no re-pin is pending')
    committed = any(e['id'] == pending['id'] for e in history)
    if a.step == 'abort':
        hold = repin_held(root, a.chain)
        require(hold is None, hold)
        if committed and history[-1].get('reverts') == pending['id']:  # reverted already (a crash before removal)
            pass
        elif committed:  # committed but not run: revert while the chain still stands at the request's boundary
            entry = history[-1]
            require(entry['id'] == pending['id'] and len(man['segments']) == entry['segment'],
                    f'{a.chain}: the re-pin {pending["id"]} has run segments; the way back is a re-pin to the old '
                    f'trainer with its own proof')
            man['trainer_history'] = history + [{
                'id': f'{entry["id"]}-revert', 'reverts': entry['id'], 'segment': entry['segment'],
                'boundary': entry['boundary'], 'from_sha256': entry['to_sha256'], 'to_sha256': entry['from_sha256'],
                'unix': time.time()}]
            man['recipe'] = dict(man['recipe'], trainer_sha256=entry['from_sha256'])
            write(cdir / 'chain.json', man)
            durable_entry(cdir / 'chain.json')
        (cdir / REPIN_PENDING).unlink()
        durable_entry(cdir / REPIN_PENDING)
        log(root, chain=a.chain, event='repin-abort', id=pending['id'], reverted=committed)
        print(json.dumps({'chain': a.chain, 'aborted': pending['id'], 'reverted': committed,
                          'next': 'plan with the launched inputs (the old trainer and its throughput record)'
                          if committed else None}))
        return 0
    # end: the commit and the new pins agree, and the arm's launch plan names a throughput record
    require(committed and history[-1]['id'] == pending['id'], f'{a.chain}: the pending re-pin is not committed')
    arm_spec = plan['arms'][c['arm']]
    arm = read(arm_spec['file']['path'])
    require(arm['trainer']['sha256'] == pending['to_sha256'] == man['recipe']['trainer_sha256']
            == plan['trainer']['sha256'], f'{a.chain}: the plan, arm file and manifest do not all name the new trainer')
    require(arm_spec['w5box_plan'] and read(arm_spec['w5box_plan']['path']).get('throughput') is not None,
            f'{a.chain}: the arm\'s launch plan names no throughput record (qualify on the new trainer first)')
    hold_required = getattr(a, 'hold_first', False) or pending.get('proof_a') is not None
    if hold_required and history[-1].get('confirm_required') is not True:
        # A split proof always needs confirmation before a second segment. Record the hold before clearing pending.
        man['trainer_history'] = history[:-1] + [dict(history[-1], confirm_required=True)]
        write(cdir / 'chain.json', man)
        durable_entry(cdir / 'chain.json')
    (cdir / REPIN_PENDING).unlink()
    durable_entry(cdir / REPIN_PENDING)
    log(root, chain=a.chain, event='repin-end', id=pending['id'], to=pending['to_sha256'])
    print(json.dumps({'chain': a.chain, 'switched': pending['id'], 'to': pending['to_sha256']}))
    return 0


def carry_cmd(a):
    doc = make_carry(a.manifest, a.boundary, a.objects, a.out)
    print(json.dumps({k: doc[k] for k in ('boundary', 'seed_root', 'after_state_sha256', 'ledger_usec')} |
                     {'checkpoint': doc['source']['checkpoint'], 'out': a.out}, indent=1))
    return 0


def quarantine(native, dest_root):
    """mtg-kernel#336: an iteration without complete.json is moved aside, so the run reruns it fresh. Its bulk
    (trajectories and their ex1 sidecars, checkpoints, S containers, and any staging file of an unfinished
    publication) is regenerable and deleted first, so the attempt keeps only its records and moved-aside attempts
    never grow a chain's hot bytes."""
    moved = []
    iterations = Path(native) / 'iterations'
    if not iterations.exists():
        return moved
    for d in sorted(p for p in iterations.iterdir() if p.is_dir()):
        if not (d / 'complete.json').exists():
            for f in sorted(d.rglob('*')):
                base = f.name.lstrip('.')
                if f.is_file() and not f.is_symlink() and (base.endswith('.stage') or base.startswith(
                        ('episode-', 'ex1-')) or f.suffix == '.bin' or base == 'checkpoint.json'):
                    f.unlink()  # a staging file (`.<name>.stage`) is an unfinished publication: never a record
            dest = Path(dest_root) / 'interrupted' / f'{Path(native).name}-{d.name}-{time.time_ns()}'
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(d), str(dest))
            moved.append({'from': d.as_posix(), 'to': dest.as_posix()})
    return moved


def lag16_schedule(doc, updates):
    """Limit the fast config path to the 16-update lag-one segments."""
    return updates == 16 and doc.get('collection_policy_lag_v1') == 1


def arm_config(arm, seed_root, offset, updates, native, source=None, ledger_source=None, ladder=None, carry=None):
    """The arm's segment config: EX1's construction keyed by the seed root (xact.build_config), sliced at the
    global update `offset`; `source` replaces the parent for every segment after the first. A CG arm's replaced
    episodes then play its ladder roster (pgrow.apply): `ladder` is the chain's verified ladder to date
    (pgrow.ladder), by default the parent alone (a chain's first segments, segcheck). Under the base's
    `collection_policy_lag_v1` every continuation also takes the previous segment's `carry` (next_carry) as its
    `collection_policy_lag_carry_v1`, and one without a carry is refused (it would silently start a fork)."""
    x = arm['x'] or {}
    parent = read(arm['parent']['path'])
    keep_offset = arm.get('keep_offset')  # absent otherwise: the config is exactly what it was
    pass_offset = arm.get('pass_offset')  # absent otherwise, as keep_offset
    pregame_advantage = arm.get('pregame_advantage')  # absent otherwise, as keep_offset
    pregame_announcement_step_scale = arm.get('pregame_announcement_step_scale')  # absent otherwise, as keep_offset
    postboard_exposure = arm.get('postboard_exposure')  # absent otherwise, as keep_offset
    try:
        base = read(arm['base']['path'])
        cfg = xact.build_config(base, parent, native, seed_root, offset,
                                updates, arm['workers'], x.get('budget'), x.get('coefficient'),
                                x.get('dose', 'primary'), ledger_source,
                                consume_iterations=lag16_schedule(base, updates),
                                prep_workers=arm.get('preparation_workers'), keep_offset=keep_offset,
                                pregame_advantage=pregame_advantage,
                                pregame_announcement_step_scale=pregame_announcement_step_scale,
                                pass_offset=pass_offset,
                                **({} if postboard_exposure is None else {'postboard_exposure': postboard_exposure}))
        if source is not None:
            qual.check_pass_offset_source(pass_offset, source, offset)
    except ValueError as exc:
        if keep_offset is None and pregame_advantage is None and pass_offset is None and postboard_exposure is None:
            raise
        raise Stop(f'{arm["arm"]}: {exc}') from exc
    if source is not None:
        if arm.get('input_contract') is not None:
            check_input_contract_source(source, arm['input_contract'], f'{arm["arm"]} continuation')
        cfg['initial_source'] = source
        if cfg.get('collection_policy_lag_v1'):
            require(carry is not None, 'a collection_policy_lag_v1 continuation needs its carry, and the previous '
                    'segment recorded none')
            cfg['collection_policy_lag_carry_v1'] = carry
        else:
            require(carry is None, 'a lag carry for a segment without collection_policy_lag_v1')
    else:
        require(carry is None, 'a lag carry for a segment that starts from the parent')
    if arm.get('record_envelope'):
        cfg['record_envelope'] = arm['record_envelope']
    if arm.get('verified_reads'):
        cfg['verified_reads'] = arm['verified_reads']
    if arm.get('ladder'):
        try:
            states = ladder if ladder is not None else \
                [(i, src) for i, src, _ in pgrow.history_states(arm['ladder'], parent['source'])] + \
                ([(pgrow.member_id(0), copy.deepcopy(parent['source']))]
                 if arm['ladder'].get('start_member', True) else [])
            pgrow.apply(cfg, arm['ladder'], states, seed_root, offset // arm['segment_updates'], offset)
        except pgrow.LadderError as exc:
            raise Stop(str(exc)) from exc
    return cfg


def chain_ladder(arm, man, cdir, offset):
    """A CG chain's verified ladder to date at `offset` (pgrow.ladder; LADDER.json in the chain directory)."""
    try:
        spec = arm['ladder']
        return pgrow.ladder(read(arm['parent']['path'])['source'], man['segments'], offset, spec,
                            Path(cdir) / 'LADDER.json', next_source, man['chain'],
                            lambda ids: pgrow.roster(man['seed_root'], offset // arm['segment_updates'], ids,
                                                     spec['roster_max']))
    except pgrow.LadderError as exc:
        raise Stop(str(exc)) from exc


def vector_tanh_dir(root):
    """Persistent host witness folder for `vector_tanh_v1`, shared across segments outside the box environment."""
    return Path(root) / 'state' / 'vector-tanh'


def settle_vector_tanh(trainer, root):
    """Settles the trainer's vector-tanh witness on the host before a stage enters w5box's metered cgroups."""
    if not sys.platform.startswith('linux'):
        return
    path = Path(trainer['path'])
    if not path.is_file() or path.suffix.lower() in ('.py', '.sh', '.ps1'):
        return
    try:
        with open(path, 'rb') as f:
            if f.read(4) != b'\x7fELF':
                return
    except OSError:
        return
    target = vector_tanh_dir(root)
    target.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, MTG_KERNEL_VECTOR_TANH_DIR=str(target))
    subprocess.run([str(path), '--settle-vector-tanh'], env=env, stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


POOLED_COLLECT_ENV = 'MTG_POOLED_COLLECT_CONFIG'


def check_dispatcher_executable(path):
    if os.name == 'posix':
        require(os.access(path, os.X_OK), f'pooled collection dispatcher must be executable: {path}')


def trainer_command(arm, config_path):
    """The trainer's argv and environment for one segment. A pooled arm (`pooled_collect`, execution only and
    outside `recipe_identity`) hands each iteration's collection to its pinned dispatcher, with its pinned
    hosts file in the environment (tools/w5/pooled_collect.py)."""
    check_pin(arm['trainer'], 'the trainer')
    argv = exe(arm['trainer']['path']) + [str(config_path)]
    env = None
    pooled = arm.get('pooled_collect')
    if pooled:
        check_pin(pooled['dispatcher'], 'the pooled-collection dispatcher')
        check_dispatcher_executable(pooled['dispatcher']['path'])
        check_pin(pooled['hosts'], 'the pooled-collection hosts file')
        argv += ['--collect-external', pooled['dispatcher']['path']]
        env = dict(os.environ, **{POOLED_COLLECT_ENV: pooled['hosts']['path']})
    return argv, env


def run_trainer(arm, config_path, deadline=None, logs=None):
    """Runs one native segment in its own process group; at `deadline` (C's wall) the group is killed. With
    `logs` (a directory) the segment's stdout replaces `trainer.out` and stderr is appended to `trainer.err`."""
    argv, env = trainer_command(arm, config_path)
    kwargs = {'creationflags': subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == 'nt' else \
        {'start_new_session': True}
    env = dict(os.environ if env is None else env)  # a pooled arm keeps its hosts file in the environment
    if arm.get('root') and not env.get('MTG_KERNEL_VECTOR_TANH_DIR'):
        target = vector_tanh_dir(arm['root'])
        target.mkdir(parents=True, exist_ok=True)
        env['MTG_KERNEL_VECTOR_TANH_DIR'] = str(target)
    if logs:
        Path(logs).mkdir(parents=True, exist_ok=True)
    out = open(Path(logs) / 'trainer.out', 'wb') if logs else None
    err = open(Path(logs) / 'trainer.err', 'ab') if logs else None
    try:
        proc = subprocess.Popen(argv, stdout=out, stderr=err, stdin=subprocess.DEVNULL, env=env, **kwargs)
        if deadline is None:
            return proc.wait(), False
        while True:
            try:
                return proc.wait(timeout=TRAINER_POLL), False
            except subprocess.TimeoutExpired:
                if time.time() >= deadline:
                    if os.name == 'nt':
                        proc.kill()
                    else:
                        try:
                            os.killpg(proc.pid, signal.SIGKILL)
                        except ProcessLookupError:
                            pass
                    return proc.wait(), True
    finally:
        for f in (out, err):
            if f:
                f.close()


# ---------------------------------------------------------------- followed trainer (arm key `follow`)
#
# An arm with `follow: true` (a C-recipe chain arm without a ladder) runs consecutive segments in one trainer process
# (mtg-kernel `native_expanded_training_run_v1 CONFIG --follow SPOOL`, module `follow_v1`). The first segment of a
# process runs as a fresh process runs it. Once its done record (`<spool>/done-NNNNNN.json`, published after the run
# has returned and released its lock) appears, the driver does the segment's bookkeeping (persist, commit) as for an
# exited trainer; for the next segment it publishes that segment's config file bytes as `<spool>/next.json` instead
# of starting a process. The trainer admits it only as a continuation of the run it just finished (every field
# equal except output_directory, iterations and the initial checkpoint, which must be that run's last output
# checkpoint pin, as next_source gives it) and runs it through the unchanged run entry point, so every record is a
# fresh process's. The flag is not a config or recipe key: configs, run.json, recipe_identity and every receipt are
# unchanged, and `follow` stays out of the recipe identity, like scratch_root.
# - Ending: whenever the driver leaves its loop (END, STOP, the guard, a failure) it creates `<spool>/STOP` for a
#   waiting process (exclusively, never through a link) and kills it only after FOLLOW_STOP_GRACE; the C wall still
#   kills a segment in flight. A carried chain whose tree check fails, or an exception, ends the process by a kill
#   and writes or deletes nothing in the tree (`Follower.abandon`).
# - Fallback: a handed segment whose process exits with a positive status and no completion.json (a refused config,
#   status FOLLOW_REFUSED, or a crash) goes back through the loop's top (settle, admission, the re-derived config,
#   quarantine) and runs in a new process, which runs it as a fresh process does; a failure there is the usual
#   failure. After a refusal the driver runs its remaining segments in plain processes and logs why. An exit by a
#   signal is never a fallback (an OOM kill stays a failure).
# - Recovery is unchanged: a crash leaves the trees a fresh process leaves (every publication is the same one), and a
#   driver start begins a new process. Each process has its own spool (`chains/<name>/follow/<pid>-<ns>`; earlier
#   ones are removed at a start) and a waiting trainer whose parent has ended exits, so no two processes share one.
# - Accounting: per-update ledger_usec comes from the chain cgroup and is unchanged. A receipt's
#   driver_process_cpu_seconds (the trainer's process CPU, record_process_cpu) is cumulative over the segments of
#   one process. Every followed segment's commit line (cut ones included) and segment-done log row name the process
#   (`trainer_pid`, and `trainer_run`: the run's index in that process, 0 for its first) and the segment's attempts in
#   this driver (`trainer_attempts`, each with `trainer_from_iteration`: the iterations it found complete), so a
#   reader differences it only within one attempt. A segment finished after a driver restart (recovered or late
#   commits) has no such fields, as before. qual.summarize differences within a run, which a crash and resume inside
#   one segment already broke before this change. trainer.out holds every segment of one process.
# - Memory: the process keeps its working set and its caches between segments; its peak is one segment's.

FOLLOW_POLL = 0.05  # how often the driver looks for a followed trainer's done record or exit
FOLLOW_REFUSED = 3  # mtg-kernel follow_v1::REFUSED_EXIT_CODE: a refused next config, nothing of it ran
FOLLOW_STOP_GRACE = 30.0
FOLLOW_SPOOLS = 'follow'  # chains/<name>/follow/<spool of one process>
FOLLOW_DRIVER_LOCK = 'driver.lock'  # follow_v1::driver_lock::NAME


def follow_done_name(index):
    return f'done-{index:06d}.json'


class Follower:
    """A chain's followed trainer process (module section "followed trainer")."""

    def __init__(self, arm, cdir, logs):
        self.arm, self.cdir, self.logs = arm, Path(cdir), Path(logs)
        self.proc = self.spool = self.pid = None
        self.driver_lock = None
        self.files = ()
        self.runs = 0  # complete runs of the current process (the next done record's index)
        self.active = False  # a run is in flight (set before its start or hand-over, cleared at its done record)
        self.handed = False  # whether the run in flight, or the last one, was handed to a waiting process
        self.attempt = {}  # the last run attempted: its process and its run index there

    def alive(self):
        return self.proc is not None and self.proc.poll() is None

    def waiting(self):
        """A live process whose last run published its done record and that has no run in flight."""
        return (self.alive() and not self.active and self.runs > 0 and
                (self.spool / follow_done_name(self.runs - 1)).exists())

    def detail(self):
        """The last run attempted: its process and its run index there (0 for a process's first), whether or not
        it completed."""
        return dict(self.attempt)

    def run(self, config_path, deadline=None):
        """Runs one segment, handed to the waiting process or in a new one. Returns (exit code, killed) as
        run_trainer does, with (0, False) once the segment's done record is published (the process then waits)."""
        check_pin(self.arm['trainer'], 'the trainer')
        if self.waiting():
            self.handed = self.active = True
            self.attempt = {'trainer_pid': self.pid, 'trainer_run': self.runs}
            self.hand(config_path)
        else:
            self.close()
            self.handed, self.active = False, True
            self.start(config_path)
            self.attempt = {'trainer_pid': self.pid, 'trainer_run': 0}
        while True:
            if (self.spool / follow_done_name(self.runs)).exists():
                self.runs += 1
                self.active = False
                return 0, False
            code = self.proc.poll()
            if code is not None:
                if (self.spool / follow_done_name(self.runs)).exists():  # published, then exited
                    self.runs += 1
                self.release()
                return code, False
            if deadline is not None and time.time() >= deadline:
                kill_group(self.proc)
                code = self.proc.wait()
                self.release()
                return code, True
            time.sleep(FOLLOW_POLL)

    def start(self, config_path):
        spools = self.cdir / FOLLOW_SPOOLS
        if spools.exists() and not is_link(spools):
            for old in spools.iterdir():  # earlier processes' spools
                if old.is_dir() and not is_link(old):
                    shutil.rmtree(old, ignore_errors=True)
        self.spool = spools / f'{os.getpid()}-{time.time_ns()}'
        self.spool.mkdir(parents=True)
        self.logs.mkdir(parents=True, exist_ok=True)
        out = open(self.logs / 'trainer.out', 'wb')
        err = open(self.logs / 'trainer.err', 'ab')
        self.files = (out, err)
        try:
            self.driver_lock = lock(self.spool / FOLLOW_DRIVER_LOCK)
            require(self.driver_lock is not None, f'cannot hold the follow driver lock: {self.spool}')
            self.proc = subprocess.Popen(exe(self.arm['trainer']['path']) +
                                         [str(config_path), '--follow', str(self.spool), '--follow-driver-lock'],
                                         stdout=out, stderr=err,
                                         **trainer_launch(self.arm))
        except BaseException:
            self.release()
            raise
        self.pid, self.runs = self.proc.pid, 0

    def hand(self, config_path):
        """Publishes the config's bytes as next.json: written aside and synced, renamed, the directory synced."""
        tmp = self.spool / f'.next.json.{time.time_ns()}.tmp'
        with open(tmp, 'wb') as f:
            f.write(Path(config_path).read_bytes())
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, self.spool / 'next.json')
        if os.name != 'nt':
            fsync_path(self.spool)

    def release(self):
        if self.driver_lock is not None:
            self.driver_lock.close()
            self.driver_lock = None
        for f in self.files:
            f.close()
        self.files = ()
        self.proc = None
        self.active = False

    def spool_real(self):
        """The spool and the folder holding it are plain directories (no link to follow)."""
        return (self.spool is not None and not is_link(self.spool) and not is_link(self.spool.parent) and
                self.spool.is_dir())

    def stop_file(self):
        """Creates the spool's STOP file exclusively and without following a link; False if it cannot."""
        if not self.spool_real():
            return False
        path = self.spool / 'STOP'
        try:
            if os.name == 'nt':
                from _winapi import CloseHandle, CreateFile, GENERIC_WRITE
                # CREATE_NEW applies to the directory entry itself when OPEN_REPARSE_POINT is set.
                create_new, open_reparse_point = 1, 0x00200000
                share_read_write_delete = 7
                handle = CreateFile(str(path), GENERIC_WRITE, share_read_write_delete, 0,
                                    create_new, open_reparse_point, 0)
                CloseHandle(handle)
                return True
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, 'O_NOFOLLOW', 0))
        except OSError:
            return False
        os.close(fd)
        return True

    def close(self):
        """STOP for a waiting process (killed after FOLLOW_STOP_GRACE, or at once when STOP cannot be created
        safely), a kill for any other live one; then the spool is removed if it is still a plain directory."""
        if self.proc is not None:
            if self.waiting() and self.stop_file():
                try:
                    self.proc.wait(timeout=FOLLOW_STOP_GRACE)
                except subprocess.TimeoutExpired:
                    kill_group(self.proc)
            elif self.alive():
                kill_group(self.proc)  # a run in flight (an exception in the driver), or no safe STOP: no grace
            self.proc.wait()
            self.release()
        if self.spool_real():
            shutil.rmtree(self.spool, ignore_errors=True)
        self.spool = None
        self.runs = 0

    def abandon(self):
        """Ends the process without writing or deleting anything in the chain's tree (a carried chain whose tree
        check failed, or an exception): a kill of a live process; the spool is left as it is."""
        if self.proc is not None:
            if self.alive():
                kill_group(self.proc)
            self.proc.wait()
            self.release()
        self.spool = None
        self.runs = 0


def trainer_launch(arm):
    """run_trainer's process group and environment, for a followed trainer."""
    kwargs = {'creationflags': subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == 'nt' else \
        {'start_new_session': True}
    env = dict(os.environ)
    if arm.get('root') and not env.get('MTG_KERNEL_VECTOR_TANH_DIR'):
        target = vector_tanh_dir(arm['root'])
        target.mkdir(parents=True, exist_ok=True)
        env['MTG_KERNEL_VECTOR_TANH_DIR'] = str(target)
    return dict(kwargs, env=env, stdin=subprocess.DEVNULL)


def kill_group(proc):
    if os.name == 'nt':
        proc.kill()
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


# ---------------------------------------------------------------- plan

def history_relative(base):
    return sorted({e['opponent'].get('kind') for it in base['iterations'] for e in it['episodes']
                   if e.get('opponent', {}).get('kind') in retention.HISTORY_KINDS})


def recipe_identity(arm):
    """What a chain's segments depend on; a manifest with segments refuses a plan that changes it."""
    identity = {k: arm[k] for k in ('arm', 'recipe', 'base', 'parent', 'x', 'workers', 'segment_updates',
                                    'c_wall_seconds')} | {'trainer_sha256': arm['trainer']['sha256']}
    if arm.get('record_envelope'):
        identity['record_envelope'] = arm['record_envelope']
    if arm.get('verified_reads'):
        identity['verified_reads'] = arm['verified_reads']
    if arm.get('preparation_workers') is not None:
        identity['preparation_workers'] = arm['preparation_workers']
    if arm.get('ladder'):
        identity['ladder'] = arm['ladder']  # absent otherwise: existing manifests unchanged
    if arm.get('initial_opponent'):
        identity['initial_opponent'] = arm['initial_opponent']
    if arm.get('keep_offset') is not None:
        identity['keep_offset'] = arm['keep_offset']  # absent otherwise: existing manifests unchanged
    if arm.get('pass_offset') is not None:
        identity['pass_offset'] = arm['pass_offset']  # absent otherwise: existing manifests unchanged
    if arm.get('pregame_advantage') is not None:
        identity['pregame_advantage'] = arm['pregame_advantage']  # absent otherwise: existing manifests unchanged
    if arm.get('pregame_announcement_step_scale') is not None:
        identity['pregame_announcement_step_scale'] = arm['pregame_announcement_step_scale']  # absent otherwise: manifests unchanged
    if arm.get('postboard_exposure') is not None:
        identity['postboard_exposure'] = arm['postboard_exposure']  # absent otherwise: existing manifests unchanged
    if arm.get('input_contract') is not None:
        identity['input_contract'] = arm['input_contract']  # absent otherwise: existing manifests unchanged
    return identity


def pair_difference(a, b, allowed=PAIR_ONLY_KEYS):
    return sorted(k for k in set(a) | set(b) if k not in allowed and a.get(k) != b.get(k))


def check_pair(x_arm, c_arm, seed_root, scratch):
    """X chain i and C chain i: the same repeating schedule (the bases' iterations and opponent rosters, which with
    the seed root and the global update fix every episode id, deal seed, seat and opponent), and identical
    generated iterations at two offsets; X8 differs from C only in the search block and resource keys. Returns
    XS's other differences (reported)."""
    require(c_arm.get('postboard_exposure') is None,
            f'{x_arm["arm"]} and C cannot pair with postboard_exposure for {seed_root}')
    require(c_arm.get('input_contract') is None,
            f'{x_arm["arm"]} and C cannot pair with input_contract for {seed_root}')
    x_base, c_base = read(x_arm['base']['path']), read(c_arm['base']['path'])
    require(x_base['iterations'] == c_base['iterations'] and x_base.get('opponents') == c_base.get('opponents'),
            f'{x_arm["arm"]} and C use different opponent schedules for {seed_root}')
    other = set()
    for offset in (0, 1_000_003):
        x_cfg = arm_config(x_arm, seed_root, offset, 2, scratch / 'x')
        c_cfg = arm_config(c_arm, seed_root, offset, 2, scratch / 'c')
        require(x_cfg['iterations'] == c_cfg['iterations'] and x_cfg.get('opponents') == c_cfg.get('opponents'),
                f'{x_arm["arm"]} and C differ in iterations or opponents for {seed_root}')
        diff = pair_difference(x_cfg, c_cfg)
        if x_arm['arm'] == 'X8':
            require(not diff, f'X8 and C differ outside the search block for {seed_root}: {diff}')
        other |= set(diff)
    return sorted(other)


def make_plan(inputs_path):
    inputs = read(inputs_path)
    require(inputs.get('schema') == INPUTS_SCHEMA, 'not a w5-chains-inputs/v1 document')
    stage = inputs['stage']
    require(stage in STAGES, f'stage must be one of {STAGES}')
    label = inputs.get('label', f'stage{stage}')
    require(NAME.fullmatch(label) is not None, 'label must be lowercase letters, digits and dashes')
    root = Path(inputs['root'])
    require(root.is_absolute(), 'root must be absolute')
    layout_doc = read(inputs['layout'])
    layout = {k: layout_doc[k] for k in w5box.LAYOUT_KEYS}
    if layout_doc.get('grant') is not None:  # a grant box (w5box layout --grant); absent otherwise, plans unchanged
        layout['grant'] = layout_doc['grant']
    require(layout_doc.get('host_class', inputs['host_class']) == inputs['host_class'],
            'the layout was detected on another host class')
    boxes = len(layout['boxes'])
    frozen = inputs.get('frozen')
    require(stage == '0' or frozen, 'Stage 1 needs the frozen-constants record')
    c_wall = float(inputs.get('c_wall_seconds', C_WALL))
    require(c_wall > 0 and (stage == '0' or c_wall == C_WALL), 'the C wall is the frozen 7 days outside Stage 0')
    x_cap = float(inputs.get('x_cap_seconds', retention.X_CAP_SECONDS))
    require(x_cap > 0, 'x_cap_seconds must be positive')
    r_nom = inputs.get('r_nom_usec')
    require(r_nom is None or (type(r_nom) is int and r_nom > 0), 'r_nom_usec must be a positive integer')
    require(stage == '0' or r_nom is not None, 'Stage 1 needs the frozen R_nom (r_nom_usec)')
    byte_cap = int(inputs.get('byte_cap', BYTE_CAP))
    # Independent chains (Stage 0 plans only): no W5 matched-work holds. A closing chain's box does not freeze the
    # node's other chains (w5box `handoff` off) and supervise starts no filler in an ended chain's box.
    independent = inputs.get('independent', False)
    require(independent in (True, False), 'independent is true or false')
    require(not independent or stage == '0', 'independent chains are a Stage 0 plan option')
    # A plan that owns a subset of the layout's boxes (w5box module docstring, "Box subsets"): independent Stage 0
    # only, so no matched-work holds or fillers reach the boxes it does not own.
    box_slots = inputs.get('box_slots')
    if box_slots is not None:
        require(independent and isinstance(box_slots, list) and box_slots and
                all(type(s) is int and 0 <= s < boxes for s in box_slots) and box_slots == sorted(set(box_slots)),
                'box_slots: distinct layout slots in increasing order, in an independent Stage 0 plan only')
        require(inputs.get('isolation') == 'none', 'box_slots: the plan runs with isolation none (a member root '
                'beside the plan that owns the partition, w5box "Box subsets")')
    arms_in, chains_in = inputs['arms'], inputs['chains']
    used = {c['arm'] for c in chains_in.values()} | {'F'}
    for a in used:
        require(a in ARMS and a in arms_in, f'arm {a} is unknown or has no inputs')
    require(not (used & set(EXTRA_C)) or (stage == '0' and independent),
            f'arms {sorted(EXTRA_C)} run only in independent Stage 0 plans')
    if stage == '1a':
        require({c['arm'] for c in chains_in.values()} == {'C', 'X8'}, 'Stage 1a runs C and X8 chains')
    if stage == '1b':
        require({c['arm'] for c in chains_in.values()} == {'XS', 'F'}, 'Stage 1b runs XS and F chains')
    tools = tools_shas()
    common = {k: pin(inputs[k]) for k in ('python', 'trainer', 'container_tool', 'base', 'layout')}
    frozen_pin = pin(frozen) if frozen else None
    carry_bytes = {}  # one read of each carry record: every check, the pin and the manifest use these bytes
    repin_bytes = {name: Path(c['repin']).read_bytes() for name, c in chains_in.items()
                   if c.get('repin') is not None}  # one read of each re-pin request (absent otherwise)
    # the input's `guards`, or an existing plan or manifest that names them (once on, never off); a linked manifest
    # counts as guarded, so the tree check below refuses it rather than dropping the guards
    guarded_names = set()
    old_plan = Path(root) / 'plan' / label / 'CHAINS-PLAN.json'
    old_guarded = set()
    if old_plan.is_file() and not old_plan.is_symlink():
        old_guarded = {n for n, e in (read(old_plan).get('chains') or {}).items() if isinstance(e, dict) and e.get('guards')}
    for name, c in chains_in.items():
        man_path = Path(root) / 'chains' / name / 'chain.json'
        if (c.get('guards') or name in old_guarded or man_path.is_symlink()
                or (man_path.is_file() and read(man_path).get('guards'))):
            guarded_names.add(name)
    for name in sorted(guarded_names):  # before any write: the root, existing or not, is canonical and unlinked
        if Path(root).exists() or Path(root).is_symlink():
            carried_trees_unlinked(root, name)
        else:
            absolute = os.path.abspath(root)
            require(os.path.realpath(absolute) == absolute and '..' not in Path(root).parts,
                    f'{name}: {root} must be a canonical path with no link in it')
    for name in repin_bytes:  # before any write: the chain is held, its tree real and unlinked
        require(Path(root).exists() and (Path(root) / 'chains' / name / 'chain.json').exists(),
                f'{name}: a re-pin needs the chain\'s existing manifest in this root')
        carried_trees_unlinked(root, name)
    carried_names = [n for n, c in chains_in.items() if c.get('carry') is not None]
    require(not carried_names or len(carried_names) == len(chains_in),
            'a plan with a carried chain carries every chain (no ordinary chain shares its roots)')
    for name, c in sorted(chains_in.items()):  # before any write: a carried plan never writes in the old root
        if c.get('carry') is not None:
            carry_bytes[name] = Path(c['carry']).read_bytes()
            check_carry_roots(json.loads(carry_bytes[name]), name, root, inputs.get('scratch_root'))
            carried_dirs_apart(json.loads(carry_bytes[name]), name, root, inputs.get('scratch_root'))
            if Path(root).exists():
                carried_trees_unlinked(root, name)
    arms, arm_paths = {}, {}
    for a in sorted(used):
        spec = arms_in[a]
        recipe, ret = ARMS[a]
        length = int(spec.get('segment_updates', SEGMENT_UPDATES[a]))
        require(1 <= length <= 4096, f'{a}: segment_updates must be 1 to 4096')
        bpu = int(spec['bytes_per_update'])
        require(bpu > 0 and int(spec['memory_max_bytes']) > 0 and int(spec['workers']) >= 1,
                f'{a}: bytes_per_update, memory_max_bytes and workers are required')
        # Between two prunes a chain holds its 64 kept segments, the one in flight at the census and the
        # GUARD_SEGMENTS its verdict admits.
        require(a == 'F' or (retention.TRAJECTORY_SEGMENTS + 1 + GUARD_SEGMENTS) * length * bpu <= HOT_CAP_BYTES,
                f'{a}: {retention.TRAJECTORY_SEGMENTS + 1 + GUARD_SEGMENTS} segments of {length} updates at {bpu} '
                'bytes pass the 60 GB per-chain hot cap')
        base = pin(spec.get('base', inputs['base']))
        base_doc = read(base['path'])
        # `initial_opponent: "segment-start"` (an extra C-recipe arm of an independent Stage 0 plan only) admits the
        # base's `initial` opponent kind, which the native run binds to its initial source: each segment's start
        # state. The arm then plays a lagged self that resets every segment (G(i)'s block-start opponent with the
        # segment as the block). Every other history-relative kind stays refused.
        initial_opponent = spec.get('initial_opponent')
        require(initial_opponent in (None, INITIAL_SEGMENT_START),
                f'{a}: initial_opponent is {INITIAL_SEGMENT_START!r} or absent')
        # An independent plan never runs its filler (no filler boxes), so F may mirror its arms' base and parent.
        extra = (a in EXTRA_C or a == 'F') and stage == '0' and independent
        require(initial_opponent is None or extra,
                f'{a}: initial_opponent is for extra C-recipe arms of independent Stage 0 plans only')
        allowed = ['initial'] if initial_opponent else []
        require(not [k for k in history_relative(base_doc) if k not in allowed],
                f'{a}: the base uses history-relative opponents, which segments would change')
        parent = read(spec['parent'])
        fresh = parent.get('fresh') is True
        require(not fresh or extra,
                f'{a}: a fresh parent (no checkpoint) is for extra C-recipe arms of independent Stage 0 plans only')
        ladder = None
        if a in LADDER_ARMS:
            try:
                ladder = pgrow.check_spec(spec.get('ladder'), base_doc, length, retention.C_LONG_STRIDE,
                                          parent['source'], pin)
            except ValueError as exc:
                raise Stop(f'{a}: {exc}') from exc
            require(ladder.get('start_member', True) or initial_opponent,
                    f'{a}: a fresh-start ladder plays `initial` before its first state (needs initial_opponent)')
        else:
            require('ladder' not in spec, f'{a}: only a CG or CH arm plays a checkpoint ladder')
        x = None
        if recipe == 'X':
            require(type(spec.get('budget')) is int and spec['budget'] > 0 and spec.get('dose') in xact.DOSES
                    and isinstance(spec.get('coefficient'), (int, float)) and spec['coefficient'] > 0,
                    f'{a}: an X arm needs budget, coefficient and dose')
            x = {'budget': spec['budget'], 'coefficient': float(spec['coefficient']), 'dose': spec['dose']}
        else:
            require(not {'budget', 'coefficient', 'dose'} & set(spec), f'{a}: a C-recipe arm has no search block')
        prep_workers = spec.get('preparation_workers')
        require(prep_workers is None or (recipe == 'X' and type(prep_workers) is int and 1 <= prep_workers <= 32),
                f'{a}: preparation_workers is an integer 1..32 on X-recipe arms only')
        envelope = spec.get('record_envelope')
        require(envelope is None or envelope in RECORD_ENVELOPES,
                f'{a}: record_envelope is one of {RECORD_ENVELOPES}')
        verified_reads = spec.get('verified_reads')
        require(verified_reads is None or verified_reads in VERIFIED_READS,
                f'{a}: verified_reads is one of {VERIFIED_READS}')
        # keep_offset: the London keep-offset schedule {b0, end_update, shape} (qual.validate_keep_offset), stamped
        # into each opening episode by update (a chain's updates count from 0 at its fork point). It needs a base
        # with openings and is part of the arm's frozen recipe. Absent (or null): nothing changes.
        keep_offset = spec.get('keep_offset')
        if keep_offset is not None:
            # The trainer refuses the offset with any search (EX1) block, which every X-recipe arm carries: it would
            # collect games and fail at its first update. (The base's loss and backend are checked by the validator.)
            require(recipe == 'C', f'{a}: keep_offset trains only on the plain CPU update of a C-recipe arm')
            try:
                keep_offset = qual.validate_keep_offset(keep_offset, base_doc)
            except ValueError as exc:
                raise Stop(f'{a}: {exc}') from exc
        # pass_offset: the priority pass offset schedule {b0, end_update, shape} (qual.validate_pass_offset), stamped
        # by update into each episode with priority_windows as the trainer's priority_pass_offset. It needs a base
        # whose every episode has priority_windows with an action-window seat and is part of the arm's frozen recipe.
        # Absent (or null): nothing changes.
        pass_offset = spec.get('pass_offset')
        if pass_offset is not None:
            require(recipe == 'C', f'{a}: pass_offset trains only on the plain CPU update of a C-recipe arm')
            try:
                pass_offset = qual.validate_pass_offset(pass_offset, base_doc)
                qual.check_pass_offset_source(pass_offset, parent['source'], 0)
            except ValueError as exc:
                raise Stop(f'{a}: {exc}') from exc
        # postboard_exposure: the declared share of post-board games {share, max_swaps, rule, seats, keep_ids}
        # (qual.validate_postboard_exposure): in that share of a chain's episodes the exposed seats play their
        # registered 75 with cards exchanged between mainboard and sideboard. It needs a game-one base with exact 60
        # and 15 registrations and is part of the arm's frozen recipe. Absent (or null): nothing changes.
        postboard_exposure = spec.get('postboard_exposure')
        if postboard_exposure is not None:
            require(recipe == 'C', f'{a}: postboard_exposure is for the plain CPU update of a C-recipe arm')
            try:
                postboard_exposure = qual.validate_postboard_exposure(postboard_exposure, base_doc)
            except ValueError as exc:
                raise Stop(f'{a}: {exc}') from exc
        # pregame_advantage: the trainer's loss_selection.pregame_advantage ("terminal_v1": the pregame decisions'
        # advantage and value target come from the game's terminal result; qual.validate_pregame_advantage). Part of
        # the arm's frozen recipe, C-recipe arms on a London base with gamma 1.0 only. Absent (or null): nothing changes.
        pregame_advantage = spec.get('pregame_advantage')
        if pregame_advantage is not None:
            require(recipe == 'C', f'{a}: pregame_advantage trains only on the plain CPU update of a C-recipe arm')
            try:
                pregame_advantage = qual.validate_pregame_advantage(pregame_advantage, base_doc)
            except ValueError as exc:
                raise Stop(f'{a}: {exc}') from exc
        # pregame_announcement_step_scale: the trainer's loss_selection.pregame_announcement_step_scale (a number s,
        # 0 < s < 1: the pregame announcement rows' part of the optimizer step times s, after Adam's normalisation;
        # qual.validate_pregame_announcement_step_scale). Part of the arm's frozen recipe, only with pregame_advantage
        # terminal_v1. Absent (or null): nothing changes. The earlier pre-normalisation key is refused by name.
        require(qual.RETIRED_PREGAME_SCALE_KEY not in spec, f'{a}: ' + qual.retired_pregame_scale_message('the arm'))
        try:  # whatever the arm's pregame_advantage is: a base that names a scale key itself is refused
            qual.check_base_names_no_pregame_scale(base_doc)
        except ValueError as exc:
            raise Stop(f'{a}: {exc}') from exc
        pregame_announcement_step_scale = spec.get('pregame_announcement_step_scale')
        if pregame_announcement_step_scale is not None:
            try:
                pregame_announcement_step_scale = qual.validate_pregame_announcement_step_scale(pregame_announcement_step_scale, pregame_advantage)
            except ValueError as exc:
                raise Stop(f'{a}: {exc}') from exc
        # input_contract: opt-in converted net-8 input contract ('no-state-digest-v1' or 'no-digests-v1'). Every
        # source the arm runs (parent, non-replaced base opponents, and any ladder history states) must pin a matching
        # mtg-kernel-no-state-digest-import/v1 conversion; absent (or null): nothing changes.
        input_contract = spec.get('input_contract')
        if input_contract is not None:
            require(input_contract in INPUT_CONTRACTS,
                    f'{a}: input_contract is one of {INPUT_CONTRACTS}')
            require(recipe == 'C', f'{a}: input_contract trains only on the plain CPU update of a C-recipe arm')
            check_input_contract_source(parent.get('source'), input_contract, f'{a} parent')
            replaced_id = ladder['replaces'] if ladder is not None else None
            for opp in base_doc.get('opponents') or []:
                if replaced_id is not None and opp.get('id') == replaced_id:
                    continue
                check_input_contract_source(opp.get('source'), input_contract, f'{a} opponent {opp.get("id")}')
            if ladder is not None:
                for idx, src, _ in pgrow.history_states(ladder, parent['source']):
                    check_input_contract_source(src, input_contract, f'{a} ladder history {idx}')
        # mull_monitor: the descriptive London opening log (mull_monitor.py), kept by the scratch reaper. Absent (or
        # false): nothing changes, including the arm's tool pins.
        monitor = spec.get('mull_monitor')
        require(monitor is None or isinstance(monitor, bool), f'{a}: mull_monitor is true or absent')
        monitor = monitor is True
        if monitor:
            require(spec.get('scratch'), f'{a}: mull_monitor is kept by the scratch reaper (a scratch arm only)')
            require(any(entry['episode'].get('opening') is not None for item in base_doc['iterations']
                        for entry in item['episodes']), f'{a}: mull_monitor needs a base with an opening')
        pooled = spec.get('pooled_collect')
        if pooled is not None:
            require(isinstance(pooled, dict) and set(pooled) == {'dispatcher', 'hosts'} and recipe == 'C'
                    and int(spec['workers']) >= 2
                    and all(Path(pooled[k]).is_absolute() and Path(pooled[k]).is_file() for k in pooled),
                    f'{a}: pooled_collect names an absolute dispatcher and hosts file, for C-recipe arms '
                    f'with at least two workers')
            check_dispatcher_executable(pooled['dispatcher'])
        doc = {'schema': ARM_SCHEMA, 'arm': a, 'recipe': recipe, 'retention_arm': ret, 'root': root.as_posix(),
               'trainer': common['trainer'], 'base': base, 'parent': pin(spec['parent']), 'frozen': frozen_pin,
               'x': x, 'workers': int(spec['workers']), 'segment_updates': length, 'bytes_per_update': bpu,
               'c_wall_seconds': c_wall if recipe == 'C' and a != 'F' else None,
               'tools': tools_shas(monitor=True) if monitor else tools}
        if spec.get('scratch'):
            scratch_root = inputs.get('scratch_root')
            require(recipe == 'C' and a != 'F' and stage == '0',
                    f'{a}: scratch segments are for C-recipe chains (net-8 or S parent) in Stage 0 plans only')
            require(scratch_root and Path(scratch_root).is_absolute(), f'{a}: scratch needs an absolute scratch_root')
            full = retention.FULL_STRIDE
            require(retention.C_LONG_STRIDE % length == 0 and (full % length == 0 or length % full == 0),
                    f'{a}: a scratch segment length divides {retention.C_LONG_STRIDE} and divides or is a multiple of '
                    f'{full}, so segment ends hold every ladder state')
            require(r_nom is None, f'{a}: scratch keeps no look state (no r_nom_usec)')
            doc['scratch_root'] = Path(scratch_root).as_posix()  # absent otherwise: existing arm files unchanged
        persist_sync = spec.get('persist_sync')
        if persist_sync is not None:
            # How persist makes a scratch segment's copy durable before its marker (persist): execution only.
            require(persist_sync in PERSIST_SYNCS, f'{a}: persist_sync is one of {PERSIST_SYNCS} or absent')
            require(spec.get('scratch'), f'{a}: persist_sync is for scratch arms (it sets how persist syncs)')
            doc['persist_sync'] = persist_sync  # absent otherwise: existing arm files unchanged; not in the recipe
        follow = spec.get('follow')
        require(follow is None or isinstance(follow, bool), f'{a}: follow is true or absent')
        if follow:
            # A followed trainer admits only a config that differs from the last in its directory, iterations and
            # initial checkpoint: a C-recipe chain arm without a ladder (whose roster changes every segment).
            require(recipe == 'C' and a != 'F' and ladder is None,
                    f'{a}: follow is for C-recipe chain arms without a ladder')
            # The trainer never continues a resident-reads run: its rereads at a process start would be lost.
            require(verified_reads is None, f'{a}: follow and verified_reads resident exclude each other')
            # The trainer refuses --follow with --collect-external: a followed run collects in its own process.
            require(pooled is None, f'{a}: follow and pooled_collect exclude each other')
            doc['follow'] = True  # absent otherwise: existing arm files unchanged; never in the recipe identity
        if ladder is not None:
            doc['ladder'] = ladder  # CG only: other arm files unchanged
        if initial_opponent is not None:  # absent otherwise, so existing arm files keep their bytes
            doc['initial_opponent'] = initial_opponent
        if prep_workers is not None:  # absent otherwise, so existing arm files keep their bytes
            doc['preparation_workers'] = prep_workers
        if envelope is not None:  # absent otherwise, so every existing arm file keeps its bytes and pin
            doc['record_envelope'] = envelope
        if verified_reads is not None:  # absent otherwise, as record_envelope
            doc['verified_reads'] = verified_reads
        if keep_offset is not None:  # absent otherwise, as record_envelope
            doc['keep_offset'] = keep_offset
        if pass_offset is not None:  # absent otherwise, as record_envelope
            doc['pass_offset'] = pass_offset
        if pregame_advantage is not None:  # absent otherwise, as record_envelope
            doc['pregame_advantage'] = pregame_advantage
        if pregame_announcement_step_scale is not None:  # absent otherwise, as record_envelope
            doc['pregame_announcement_step_scale'] = pregame_announcement_step_scale
        if postboard_exposure is not None:  # absent otherwise, as record_envelope
            doc['postboard_exposure'] = postboard_exposure
        if input_contract is not None:  # absent otherwise, as record_envelope
            doc['input_contract'] = input_contract
        if monitor:  # absent otherwise, as record_envelope
            doc['mull_monitor'] = True
        if pooled is not None:  # execution only: absent otherwise, and never part of recipe_identity
            doc['pooled_collect'] = {k: pin(pooled[k]) for k in ('dispatcher', 'hosts')}
        text = json.dumps(doc, indent=1, sort_keys=True) + '\n'
        digest = w5box.sha256_bytes(text.encode('utf-8'))
        path = root / 'plan' / 'arms' / f'{a}-{digest[:12]}.json'
        if not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            if repin_bytes:  # a re-pin: complete and durable before any plan or manifest names it
                tmp = path.with_name(f'.{path.name}.{os.getpid()}.tmp')
                fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, 'O_NOFOLLOW', 0)
                             | getattr(os, 'O_BINARY', 0), 0o644)  # bytes as written (no newline translation)
                try:
                    os.write(fd, text.encode('utf-8'))
                    if os.name != 'nt':
                        os.fsync(fd)
                finally:
                    os.close(fd)
                os.replace(tmp, path)
                durable_entry(path)
            else:
                path.write_text(text, encoding='utf-8', newline='\n')
        require(sha(path) == digest, f'{path} exists with other content')
        arms[a], arm_paths[a] = doc, path
    if 'C' in arms:
        require(arms['F']['parent']['sha256'] == arms['C']['parent']['sha256'], 'the filler starts from C\'s parent')
    if 'X8' in arms_in and 'XS' in arms_in:
        require(arms_in['X8'].get('budget') == arms_in['XS'].get('budget') and
                arms_in['X8'].get('dose') == arms_in['XS'].get('dose'), 'X8 and XS share B and the dose')
    # chains, slots, seed roots and pairs
    chains, slots, pairs, partners, carry_docs, repin_docs = {}, set(), {}, {}, {}, {}
    for name, c in sorted(chains_in.items()):
        require(NAME.fullmatch(name) is not None, f'chain name {name!r}: lowercase letters, digits and dashes')
        a, slot, seed_root = c['arm'], c['slot'], c['seed_root']
        require(type(slot) is int and 0 <= slot < boxes and slot not in slots, f'{name}: bad or repeated slot')
        require(box_slots is None or slot in box_slots, f'{name}: slot {slot} is not one of the plan box_slots')
        slots.add(slot)
        if a == 'F':
            require(not independent, f'{name}: an independent plan has no filler boxes')
            require('pair' not in c, f'{name}: a filler has no pair')
            require(stage == '0' or seed_root == f'w5/filler{slot}', f'{name}: filler seed root is w5/filler<slot>')
        elif c.get('pair') is None:  # Stage 0 only: e.g. a box throughput run, every box on one seed root
            require(stage == '0' and not c.get('partner'), f'{name}: a Stage 1 chain belongs to a pair')
        else:
            p = c['pair']
            require(type(p) is int and p >= 1, f'{name}: pair must be a positive integer')
            require(stage == '0' or seed_root == f'w5/chain{p}', f'{name}: Stage 1 seed root is w5/chain<pair>')
            require(a not in EXTRA_C, f'{name}: a {a} chain has no pair')
            role = 'C' if a == 'C' else 'X'
            require(role not in pairs.setdefault(p, {}), f'pair {p} has two {role} chains')
            pairs[p][role] = name
            if c.get('partner'):
                require(a == 'XS', f'{name}: only XS names a Stage 1a partner')
                partners[p] = c['partner']
        if stage == '0':
            require(not seed_root.startswith(('w5/chain', 'w5/filler')) and seed_root != 'w5/0b',
                    f'{name}: Stage 0 seed roots stay out of Stage 1 and 0b namespaces')
        require(not (arms[a].get('scratch_root') and c.get('pair') is not None),
                f'{name}: a scratch chain has no pair (W5 selection replays need the every-64 states)')
        chains[name] = {'arm': a, 'slot': slot, 'seed_root': seed_root, 'pair': c.get('pair'),
                        'manifest': None if a == 'F' else (root / 'chains' / name / 'chain.json').as_posix()}
        if c.get('carry') is not None:  # absent otherwise: existing plans and manifests keep their bytes
            require(stage == '0' and independent and c.get('pair') is None,
                    f'{name}: a carried chain runs in an independent Stage 0 plan, without a pair')
            data = carry_bytes[name]  # the bytes the root checks read before any write
            carry_docs[name] = json.loads(data)
            require(r_nom is None, f'{name}: a carried chain keeps no look state (no r_nom_usec)')
            check_carry(carry_docs[name], name, seed_root, arms[a],
                        new=not Path(chains[name]['manifest']).exists())
            chains[name]['carry'] = {'path': Path(c['carry']).as_posix(), 'sha256': w5box.sha256_bytes(data)}
        if c.get('guards') is not None:
            require(c['guards'] is True, f'{name}: `guards` is true or absent')
        if name in guarded_names:  # absent otherwise: existing plans and manifests keep their bytes
            require(a != 'F' and stage == '0' and independent and c.get('pair') is None,
                    f'{name}: guards are for a chain of an independent Stage 0 plan without a pair')
            chains[name]['guards'] = True
        if c.get('repin') is not None:  # absent otherwise: existing plans and manifests keep their bytes
            require(a != 'F', f'{name}: a filler is not re-pinned')
            data = repin_bytes[name]
            req = json.loads(data)
            have = read(chains[name]['manifest'])
            pending = repin_pending(Path(chains[name]['manifest']).parent)
            committed = any(e['id'] == req.get('id') for e in have.get('trainer_history') or [])
            require((pending is not None and pending.get('id') == req.get('id')
                     and (pending.get('request') or {}).get('sha256') == w5box.sha256_bytes(data)) or
                    (pending is None and committed),
                    f'{name}: the re-pin {req.get("id")} is not pending with these request bytes (`repin begin` first)')
            hold = repin_held(root, name)
            require(hold is None, hold)
            require(req.get('guards') is not True or name in guarded_names,
                    f'{name}: the request switches the guards on: the plan names `guards: true` for the chain')
            if committed:  # the same request again (the plan citing the new throughput record): nothing more
                require(have['recipe']['trainer_sha256'] == req['to_sha256'] == common['trainer']['sha256'],
                        f'{name}: the committed re-pin and the plan trainer disagree')
            else:
                check_repin_request(req, name, have, to_sha=common['trainer']['sha256'],
                                    man_path=chains[name]['manifest'], arm=arms[a])
            repin_docs[name] = (req, {'path': Path(c['repin']).resolve().as_posix(),
                                      'sha256': w5box.sha256_bytes(data)}, committed)
            chains[name]['repin'] = repin_docs[name][1]
    seeds = {}
    for name, c in chains.items():
        if c['pair'] is not None:
            seeds.setdefault(c['seed_root'], set()).add(c['pair'])
    require(all(len(v) == 1 for v in seeds.values()), 'two pairs share a seed root')
    if stage != '0':
        counts = {}
        for c in chains.values():
            counts[c['arm']] = counts.get(c['arm'], 0) + 1
        require(len(chains) == boxes and len(set(counts.values())) == 1,
                f'Stage {stage} uses every box, half per arm: {counts} on {boxes} boxes')
    scratch = root / 'plan' / label / '_paircheck'
    xs_other = {}
    plan_pairs = {}
    for p, members in sorted(pairs.items()):
        if 'C' not in members and p in partners:
            cname = partners[p]
            cman_path = root / 'chains' / cname / 'chain.json'
            require(cman_path.exists(), f'pair {p}: partner {cname} has no manifest in this root')
            cman = read(cman_path)
            require(cman['arm_name'] == 'C' and cman['seed_root'] == chains[members['X']]['seed_root'],
                    f'pair {p}: partner {cname} is not C chain {p}')
            require((cman_path.parent / 'END.json').exists(), f'pair {p}: partner {cname} has not ended')
            c_arm = read(cman['arm_file']['path'])
            require(arms['F']['parent']['sha256'] == c_arm['parent']['sha256'], 'the filler starts from C\'s parent')
            members['C'] = cname
            # The external partner's arm decision, the pins it was read through (retention.arm_lag_record) and its
            # manifest's arm pin: its finalization rechecks them (external_partner_ok). Only a plain (or absent)
            # arm is admitted in this version.
            record = dict(retention.arm_lag_record(cman), pin=cman.get('arm_file'))
            require(record['status'] == retention.LAG_PLAIN,
                    f'pair {p}: Stage 1b with a lag or unverifiable partner is not supported in this version '
                    f'({cname}: {record["status"]})')
            plan_pairs[str(p)] = {'C': cname, 'X': members['X'], 'c_external': True, 'c_arm_lag': record}
        else:
            require(stage == '0' or set(members) == {'C', 'X'}, f'pair {p} needs a C and an X chain')
            if set(members) != {'C', 'X'}:
                continue
            c_arm = arms['C']
            plan_pairs[str(p)] = {'C': members['C'], 'X': members['X'], 'c_external': False}
        x_arm = arms[chains[members['X']]['arm']]
        other = check_pair(x_arm, c_arm, chains[members['X']]['seed_root'], scratch)
        if other:
            xs_other[str(p)] = other
    if stage == '1b':
        require(all(chains[n]['arm'] == 'F' or str(chains[n]['pair']) in plan_pairs for n in chains),
                'every XS chain names its Stage 1a partner')
    shutil.rmtree(scratch, ignore_errors=True)
    if repin_docs:  # a re-pin changes the trainer (and the tools, the request, the throughput record) only
        old_path = root / 'plan' / label / 'CHAINS-PLAN.json'
        require(old_path.exists(), f'a re-pin plans again under the existing label: {old_path} is missing')
        old = read(old_path)
        view = {'label': label, 'stage': stage, 'node': inputs['node'], 'root': root.as_posix(),
                'host_class': inputs['host_class'], 'cgroup_root': inputs['cgroup_root'], 'byte_cap': byte_cap,
                'hold_days': float(inputs.get('hold_days', HOLD_DAYS)), 'x_cap_seconds': x_cap,
                'c_wall_seconds': c_wall, 'r_nom_usec': r_nom, 'frozen': frozen_pin,
                'independent': True if independent else None, 'box_slots': box_slots,
                'python': common['python'], 'container_tool': common['container_tool'], 'base': common['base'],
                'layout': common['layout'], 'pairs': plan_pairs}
        for k, v in view.items():
            require(old.get(k) == v, f're-pin: the plan\'s {k} would change')
        require(sorted(old['arms']) == sorted(arms), 're-pin: the plan\'s arms would change')
        for a in arms:
            mine = {k: v for k, v in arms[a].items() if k not in ('trainer', 'tools')}
            theirs = {k: v for k, v in read(old['arms'][a]['file']['path']).items() if k not in ('trainer', 'tools')}
            require(mine == theirs, f're-pin: arm {a} would change in '
                                    f'{sorted(k for k in set(mine) | set(theirs) if mine.get(k) != theirs.get(k))}')
        for a, spec in old['arms'].items():  # the launch plans' execution settings
            if not spec.get('w5box_plan'):
                continue
            box = read(spec['w5box_plan']['path'])
            require(box.get('isolation') == inputs.get('isolation', 'partition-root') and
                    box.get('cgroup_root') == inputs['cgroup_root'] and
                    box.get('state_root') == (root / 'state').as_posix() and box.get('box_slots') == box_slots and
                    box.get('env') == {'PYTHONDONTWRITEBYTECODE': '1'},
                    f're-pin: the {a} launch plan\'s isolation, roots, slots or environment would change')
            require(all(c['memory_max_bytes'] == int(arms_in[a]['memory_max_bytes']) for c in box['chains'].values())
                    and box['filler']['memory_max_bytes'] == int(arms_in['F']['memory_max_bytes']),
                    f're-pin: the {a} launch plan\'s memory limits would change')
        require(sorted(old['chains']) == sorted(chains), 're-pin: the plan\'s chains would change')
        for n in chains:
            require({k: v for k, v in old['chains'][n].items() if k not in ('repin', 'guards')} ==
                    {k: v for k, v in chains[n].items() if k not in ('repin', 'guards')},
                    f're-pin: chain {n}\'s entry would change')
            require(not old['chains'][n].get('guards') or chains[n].get('guards'),
                    f're-pin: chain {n}\'s guards are on and stay on')
    # manifests
    for name, c in chains.items():
        if c['arm'] == 'F':
            continue
        arm = arms[c['arm']]
        header = {'schema': 'w5-chain/v1', 'chain': name, 'arm': arm['retention_arm'], 'arm_name': c['arm'],
                  'seed_root': c['seed_root'], 'pair': c['pair'], 'stage': stage, 'node': inputs['node'],
                  'recipe': recipe_identity(arm), 'frozen': frozen_pin, 'x_cap_seconds': x_cap,
                  'c_wall_seconds': c_wall, 'r_nom_usec': r_nom,
                  'snapshot_dir': (root / 'chains' / name / 'snapshots').as_posix()}
        if c.get('carry'):
            header['carry'] = carry_docs[name]
        if name in guarded_names:
            header['guards'] = True
        path = Path(c['manifest'])
        if path.exists():
            have = read(path)
            require(not have.get('guards') or name in guarded_names,
                    f'{name}: the manifest is guarded but the plan does not guard it')
            for k in ('chain', 'arm', 'arm_name', 'seed_root', 'pair', 'stage', 'frozen', 'x_cap_seconds',
                      'c_wall_seconds', 'snapshot_dir', 'carry'):
                require(have.get(k) == header.get(k), f'{name}: the manifest has another {k}')
            repin = repin_docs.get(name)
            if repin is not None and not repin[2]:  # the commit: only the trainer changes, recorded once
                differ = {k for k in set(have['recipe']) | set(header['recipe'])
                          if have['recipe'].get(k) != header['recipe'].get(k)}
                require(differ == {'trainer_sha256'}, f'{name}: a re-pin changes the trainer only, not {sorted(differ - {"trainer_sha256"})}')
                req = repin[0]
                have.setdefault('trainer_history_origin', have['recipe']['trainer_sha256'])
                have['trainer_history'] = (have.get('trainer_history') or []) + [{
                    'id': req['id'], 'segment': req['segment'], 'boundary': req['boundary'],
                    'from_sha256': req['from_sha256'], 'to_sha256': req['to_sha256'],
                    'to_path': common['trainer']['path'], 'request': repin[1], 'proof': req['proof'],
                    **({'proof_a': req['proof_a']} if req.get('proof_a') is not None else {}),
                    'unix': time.time()}]
                have['recipe'] = dict(have['recipe'], trainer_sha256=header['recipe']['trainer_sha256'])
            require(not have['segments'] or have['recipe'] == header['recipe'],
                    f'{name}: the recipe changed after the chain started' +
                    (' (keep_offset differs)' if have['recipe'].get('keep_offset') != header['recipe'].get(
                        'keep_offset') else '') +
                    (' (pass_offset differs)' if have['recipe'].get('pass_offset') != header['recipe'].get(
                        'pass_offset') else '') +
                    (' (pregame_advantage differs)' if have['recipe'].get('pregame_advantage') != header[
                        'recipe'].get('pregame_advantage') else '') +
                    (' (pregame_announcement_step_scale differs)' if have['recipe'].get('pregame_announcement_step_scale') != header[
                        'recipe'].get('pregame_announcement_step_scale') else '') +
                    (' (postboard_exposure differs)' if have['recipe'].get('postboard_exposure') != header[
                        'recipe'].get('postboard_exposure') else ''))
            require(have.get('r_nom_usec') in (None, r_nom), f'{name}: R_nom is frozen in the manifest')
            have.update(recipe=header['recipe'], arm_file=pin(arm_paths[c['arm']]), r_nom_usec=r_nom)
            if name in guarded_names:  # once on, never off: the guards only refuse, outputs are unchanged
                have['guards'] = True
            write(path, have)
            if repin is not None:  # the commit's manifest entry made durable
                durable_entry(path)
        else:
            write(path, dict(header, arm_file=pin(arm_paths[c['arm']]), launched_unix=None, segments=[]))
    # w5box launch plans, one per arm (a throughput record binds one arm)
    plan_dir = root / 'plan' / label
    py = common['python']
    filler = {'argv': [py['path'], str(HERE / 'chains.py'), '_filler', '--arm-file', arm_paths['F'].as_posix(),
                       '--seed-root', '{seed_root}', '--slot', '{slot}', '--seq', '{seq}'],
              'binary': py, 'config': pin(arm_paths['F']), 'memory_max_bytes': int(arms_in['F']['memory_max_bytes']),
              'seed_root_template': 'w5/filler{j}'}
    w5plans = {}
    for a in sorted({c['arm'] for c in chains.values()} - {'F'}):  # filler boxes run through `w5box.py fill`
        spec = {'box_slot': None, 'arm': a, 'binary': py, 'config': pin(arm_paths[a]),
                'argv': [py['path'], str(HERE / 'chains.py'), '_drive', '--arm-file', arm_paths[a].as_posix(),
                         '--chain', '{chain}', '--seed-root', '{seed_root}', '--state', '{state}',
                         '--ledger-source', '{ledger_source}'],
                'memory_max_bytes': int(arms_in[a]['memory_max_bytes'])}
        doc = {'schema': w5box.PLAN_SCHEMA, 'host_class': inputs['host_class'], 'layout': layout,
               'cgroup_root': inputs['cgroup_root'], 'state_root': (root / 'state').as_posix(),
               'isolation': inputs.get('isolation', 'partition-root'), 'stage': stage,
               'env': {'PYTHONDONTWRITEBYTECODE': '1'}, 'filler': filler,
               'chains': {n: dict(spec, box_slot=c['slot'], seed_root=c['seed_root'], handoff=not independent)
                          for n, c in sorted(chains.items()) if c['arm'] == a}}
        if box_slots is not None:  # absent otherwise: existing launch plans keep their bytes
            doc['box_slots'] = box_slots
        if arms_in[a].get('throughput'):
            doc['throughput'] = pin(arms_in[a]['throughput'])
        path = plan_dir / f'w5box-{a}.json'
        write(path, doc)
        w5plans[a] = pin(path)
    plan = {'schema': PLAN_SCHEMA, 'label': label, 'stage': stage, 'node': inputs['node'], 'root': root.as_posix(),
            'inputs': pin(inputs_path), 'frozen': frozen_pin, 'host_class': inputs['host_class'],
            'cgroup_root': inputs['cgroup_root'], 'byte_cap': byte_cap,
            'hold_days': float(inputs.get('hold_days', HOLD_DAYS)),
            'x_cap_seconds': x_cap, 'c_wall_seconds': c_wall, 'r_nom_usec': r_nom, **common, 'tools': tools,
            **({'independent': True} if independent else {}),
            **({'box_slots': box_slots} if box_slots is not None else {}),
            'arms': {a: {'file': pin(arm_paths[a]), 'w5box_plan': w5plans.get(a),
                         'throughput': bool(arms_in[a].get('throughput')),
                         'segment_updates': arms[a]['segment_updates'],
                         'bytes_per_update': arms[a]['bytes_per_update']} for a in arms},
            'chains': chains, 'pairs': plan_pairs, 'xs_recipe_differences': xs_other}
    path = plan_dir / 'CHAINS-PLAN.json'
    write(path, plan)
    if repin_docs:  # everything a re-pinned chain's next start reads: contents and directory entries durable
        for p in [*arm_paths.values(), *(Path(w['path']) for w in w5plans.values()), path]:
            if os.name != 'nt':
                fsync_path(p)
            durable_entry(p)
    return path, plan


def load_plan(path, check=True):
    plan = read(path)
    require(plan.get('schema') == PLAN_SCHEMA, 'not a w5-chains-plan/v1 document')
    if check:
        for key in ('python', 'trainer', 'container_tool', 'base', 'layout'):
            check_pin(plan[key], key)
        if plan['frozen']:
            check_pin(plan['frozen'], 'the frozen-constants record')
        for a, spec in plan['arms'].items():
            check_pin(spec['file'], f'arm file {a}')
            if spec['w5box_plan']:
                check_pin(spec['w5box_plan'], f'w5box plan {a}')
        require(plan['tools'] == tools_shas(), 'the W5 tools changed since the plan was written; plan again')
    return plan


def load_arm(path):
    arm = read(path)
    require(arm.get('schema') == ARM_SCHEMA, 'not a w5-arm/v1 document')
    require(arm['tools'] == tools_shas(monitor=bool(arm.get('mull_monitor'))),
            'the W5 tools differ from the arm file pins')
    for key in ('trainer', 'base', 'parent'):
        check_pin(arm[key], key)
    if (arm.get('ladder') or {}).get('history'):
        check_pin(arm['ladder']['history'], 'the ladder history')
    if arm['frozen']:
        check_pin(arm['frozen'], 'the frozen-constants record')
    return arm


# ---------------------------------------------------------------- chain state

def chain_dir(root, name):
    return Path(root) / 'chains' / name


def read_end(root, name):
    path = chain_dir(root, name) / 'END.json'
    return read(path) if path.exists() else None


def stopped(root, cdir):
    return (Path(root) / 'STOP').exists() or (Path(cdir) / 'STOP').exists()


def latest(man, persisted=False, *, read_receipt=True):
    """(latest boundary, its receipt or None) from the manifest's segments; with `persisted`, an in-flight
    (mounted) scratch segment is skipped, so the boundary survives a reboot."""
    segs = man['segments']
    for seg in reversed(segs):
        if persisted and mounted(seg['root']):
            continue
        n = completed(seg['root'])
        if n:
            receipt = read(Path(seg['root']) / 'iterations' / f'{n - 1:06d}' / 'complete.json') if read_receipt else None
            return seg['offset'] + n, receipt
    return carry_start(man), None  # nothing completed: the parent (0), or a carried chain's start B


def receipt_at(man, boundary):
    """The completed iteration receipt of boundary b (update b - 1)."""
    seg = next(s for s in reversed(man['segments']) if s['offset'] < boundary)
    return read(Path(seg['root']) / 'iterations' / f'{boundary - 1 - seg["offset"]:06d}' / 'complete.json')


def end_doc(name, arm_name, reason, boundary, receipt, by, **detail):
    return {'schema': END_SCHEMA, 'chain': name, 'arm': arm_name, 'reason': reason, 'last_valid_boundary': boundary,
            'ledger_usec': ((receipt or {}).get('chain_ledger') or {}).get('usec'), 'by': by,
            'unix': round(time.time(), 3), 'detail': detail}


def admitted(cdir):
    path = Path(cdir) / 'ADMITTED.json'
    return read(path)['count'] if path.exists() else 0


def guard_admit(root, cdir, chain):
    """Admission for one segment run (a new segment or a rerun of an unfinished one): a fresh `ok` verdict from
    supervise whose ceiling for this chain is above the chain's admissions so far (ADMITTED.json, counted here).
    Supervise reads every chain's count before it counts bytes and sets the ceiling to it plus GUARD_SEGMENTS, so
    whatever any verdict admits after a census (one run in flight and GUARD_SEGMENTS more, retries and their moved
    aside attempts included) is inside that verdict's reservation, and a stopped supervise admits nothing more.
    Returns (admitted, why, seconds before the next look): GUARD_POLL, or GUARD_CEILING_POLL with FAST_GUARD_WAITS
    when the only refusal is the ceiling of a fresh ok verdict (supervise's next verdict raises it)."""
    path = Path(root) / 'GUARD.json'
    if not path.exists():
        return False, 'no guard verdict', GUARD_POLL
    g = read(path)
    if time.time() - g.get('unix', 0) > GUARD_MAX_AGE:
        return False, 'the guard verdict is stale (is supervise running?)', GUARD_POLL
    if not g.get('ok'):
        return False, f'the byte guard refuses ({g.get("used_bytes")} used)', GUARD_POLL
    count = admitted(cdir)
    ceilings = g.get('ceilings', {})
    if count >= ceilings.get(chain, 0):
        return False, f'admission {count} is past this verdict\'s ceiling (is supervise running?)', \
            GUARD_CEILING_POLL if FAST_GUARD_WAITS and chain in ceilings else GUARD_POLL
    write(Path(cdir) / 'ADMITTED.json', {'count': count + 1})
    return True, 'ok', None


def reached_stop(man, ledger_source):
    """The latest boundary's ledger is at or past the ledger source's `stop_at_usec` (resume to R_i). The native
    trainer stops after that boundary; when it was a segment's last update the segment is complete, so the next
    segment must not start (it would run one more update before its own check)."""
    if not ledger_source or not Path(ledger_source).exists():
        return False
    stop = read(ledger_source).get('stop_at_usec')
    _, receipt = latest(man)
    usec = ((receipt or {}).get('chain_ledger') or {}).get('usec')
    return stop is not None and usec is not None and usec >= stop


def end_at_stop(a, arm, root, cdir, man):
    boundary, receipt = latest(man)
    write_once(cdir / 'END.json', end_doc(a.chain, arm['arm'], 'x-stop-at', boundary, receipt, 'driver',
                                          stop_at_usec=read(a.ledger_source)['stop_at_usec']))
    log(root, chain=a.chain, event='end', reason='x-stop-at', boundary=boundary)
    return 0


def segment_json(cfg):
    """The same sorted, indent-one JSON as write. Large schedules repeat the same deck arrays thousands of
    times. Format each distinct array once per config, using compact sorted JSON as an exact cache key.
    Only the two deck fields are factored out. All other values still pass through the ordinary encoder."""
    marker = '__w5_deck_array__'
    cache, arrays, iterations = {}, [], []
    for item in cfg['iterations']:
        episodes = []
        for entry in item['episodes']:
            episode = entry['episode'].copy()
            # The encoder visits lists in order and these two keys in sorted order. The array is the value
            # of a field six levels down (config, iterations, item, episodes, entry, episode).
            for key in ('registered', 'selected'):
                if key in episode:
                    decks = episode[key]
                    compact = json.dumps(decks, sort_keys=True)
                    if compact not in cache:
                        cache[compact] = json.dumps(decks, indent=1, sort_keys=True).replace('\n', '\n      ')
                    arrays.append(cache[compact])
                    episode[key] = marker
            episodes.append(dict(entry, episode=episode))
        iterations.append(dict(item, episodes=episodes))
    shell = json.dumps(dict(cfg, iterations=iterations), indent=1, sort_keys=True)
    parts = shell.split(json.dumps(marker))
    if len(parts) != len(arrays) + 1:  # another field or key contains the marker
        return json.dumps(cfg, indent=1, sort_keys=True)
    pieces = [parts[0]]
    for array, rest in zip(arrays, parts[1:]):
        pieces.extend((array, rest))
    return ''.join(pieces)


def manifest_json(man):
    """Render the growing segment list in write's sorted, indent-one format. Rebuild it from the current
    manifest every time, with the ordinary encoder for the header and any nonstandard segment layout."""
    rows = []
    fields = {'config', 'offset', 'root', 'updates'}
    quote = json.encoder.encode_basestring_ascii
    for seg in man['segments']:
        if (type(seg) is not dict or seg.keys() != fields or type(seg['config']) is not str or
                type(seg['root']) is not str or type(seg['offset']) is not int or type(seg['updates']) is not int):
            return json.dumps(man, indent=1, sort_keys=True)
        rows.append(f'  {{\n   "config": {quote(seg["config"])},\n   "offset": {seg["offset"]},\n'
                    f'   "root": {quote(seg["root"])},\n   "updates": {seg["updates"]}\n  }}')
    shell = json.dumps(dict(man, segments=[]), indent=1, sort_keys=True)
    if not rows:
        return shell
    # Only a top-level key starts after a literal newline and one space. Newlines in strings are escaped.
    before, after = shell.split('\n "segments": []')
    return before + '\n "segments": [\n' + ',\n'.join(rows) + '\n ]' + after


class Lag16Snapshot:
    """One freshly encoded lag-one config, for the scratch reaper's read just before launch."""
    def __init__(self):
        self.raw = None

    def encode(self, cfg):
        text = segment_json(cfg) if sys.version_info < (3, 13) else json.dumps(cfg, indent=1, sort_keys=True)
        # Both encoders escape non-ASCII characters. Never retain more than the trainer's input limit.
        capture = cfg.get('collection_policy_lag_v1') == 1 and len(text) < 16 * 1024 * 1024
        self.raw = (text + '\n').encode('utf-8') if capture else None
        return text

    def lagged(self, path):
        # An unfinished config on restart was compared as JSON, not freshly encoded. Always parse it.
        expected, self.raw = self.raw, None
        if expected is None:
            return bool(read(path).get('collection_policy_lag_v1'))
        data = Path(path).read_bytes()
        return data == expected or bool(json.loads(data.decode('utf-8')).get('collection_policy_lag_v1'))


def current_segment(arm, man, man_path, ledger_source, *, lag_snapshot=None):
    """The segment to run: the manifest's last one while it is unfinished (its config re-derived and compared),
    else a new one appended."""
    cdir = Path(man_path).parent
    length = arm['segment_updates']
    segs = man['segments']
    if segs and not (Path(segs[-1]['root']) / 'completion.json').exists():
        s = len(segs) - 1
    else:
        s = len(segs)
    start = carry_start(man)  # 0 unless the chain is carried (its segment s then starts at global update B + s L)
    offset = start + s * length
    native = cdir / f'seg-{s:05d}'
    source = next_source(segs[s - 1]['root']) if s > 0 else carry_source(man)
    # collection_policy_lag_v1: a later segment carries the lag (next_carry). The first segment has none: from the
    # parent it starts the lag afresh, and a carried chain under the lag is refused (make_carry, arm_config).
    carry = next_carry(segs[s - 1]['root']) if s > 0 else None
    ladder = chain_ladder(arm, man, cdir, offset) if arm.get('ladder') else None
    cfg = arm_config(arm, man['seed_root'], offset, length, native, source, ledger_source, ladder, carry)
    path = cdir / 'segments' / f'seg-{s:05d}.json'
    if path.exists():
        require(read(path) == cfg, f'{path} differs from the segment config derived from the pins')
    else:
        # Python 3.13 and later already use the C encoder for indented JSON.
        encode = None
        if lag16_schedule(cfg, length):
            if lag_snapshot is not None:
                encode = lag_snapshot.encode
            elif sys.version_info < (3, 13):
                encode = segment_json
        write(path, cfg, encode=encode)
    if s == len(segs):
        require(all(seg['offset'] == start + i * length for i, seg in enumerate(segs)),
                'manifest offsets are not contiguous')
        segs.append({'config': path.as_posix(), 'offset': offset, 'root': native.as_posix(), 'updates': length})
        fast_manifest = sys.version_info < (3, 13) and lag16_schedule(cfg, length)
        write(man_path, man, encode=manifest_json if fast_manifest else None)
    return s, path, native


# ---------------------------------------------------------------- scratch segments (RAM-backed transient files)
#
# An arm with `scratch_root` (C only, Linux, run as root) runs each segment in a scratch directory (e.g. under
# /dev/shm) bind-mounted over the segment's usual directory, so every config, receipt and record keeps the path it
# would have on the root's volume (the trainer refuses a symlink in its publication path; a mount point is a plain
# directory). While the trainer runs, a reaper in the driver deletes the transient bulk of every completed
# iteration but the newest (trajectories and checkpoints: regenerable, never read again by the run). When the
# segment ends (complete, or cut by the C wall), the records and the newest checkpoint are copied to a directory
# on the root's volume, the mount is removed, and the copy replaces the (empty) segment directory by one rename.
# An unfinished scratch segment found at a driver start is discarded and rerun from the previous segment's
# persisted checkpoint (native runs are deterministic; a reaped run cannot resume natively). Full states are kept
# at segment ends only. For a segment length L that divides 64, every state rolling retention keeps is a segment end,
# so the chain keeps exactly what a plain chain of length L keeps, and its other ends are pruned by the same rule. For
# a longer L (a multiple of 64) there is no such parity: the recent-window stride is L, and a 64-multiple a plain chain
# keeps may be gone (at L = 128 and latest 128 a plain chain keeps state 64; the scratch chain reaped it). A boundary
# in that window is rebuilt by a replay of at most L - 1 updates from the preceding segment end while that end is
# still kept; once that end has left the window the replay starts from the last 4,096-ladder state (up to 4,095
# updates; at L = 128 and latest 4,224, boundary 192 replays from 0). Either way the 4,096 ladder is exact, and a
# restart reruns at most L updates; scratch chains take no pair (W5 selection) and no look. An END (wall, operator,
# OOM) names a persisted boundary only.

SCRATCH_BULK = ('episode-', 'ex1-')
REAP_EVERY = 0.5
# Regenerable per-iteration and per-run records (commands, inputs, the run identity) are persisted gzip-compressed
# as <name>.gz; receipts (complete.json, update.json, collection.json, completion.json) stay plain for the index.
PERSIST_MARKER = '.scratch-persisted.json'  # written last (fsynced): only a marked staging copy is promoted
SCRATCH_GZIP = ('collect-command.json', 'update-command.json', 'update-input.json', 'run.json')
PERSIST_SYNCS = ('syncfs',)  # arm key persist_sync: absent (per-file and per-directory fsync) or one of these


def scratch_dir(arm, cdir, native):
    return Path(arm['scratch_root']) / Path(cdir).name / Path(native).name


def scratch_bulk(path):
    base = path.name.lstrip('.')
    return base.startswith(SCRATCH_BULK) or base == 'checkpoint.json' or path.suffix == '.bin' or \
        base.endswith('.stage')


def full_state_file(path):
    """A checkpoint or an S container: the files of a full train state among a segment's bulk."""
    return path.name == 'checkpoint.json' or path.suffix == '.bin'


def reap(native, opening_log=None):
    """Deletes the transient bulk of every completed iteration except the newest; returns the number of files.
    It visits every completed iteration (persist's final pass); the reaper thread's ticks use a Reaper.
    `opening_log`: see reap_iteration. Under `collection_policy_lag_v1` the second newest keeps its full state too:
    the running update plays its batch on it, and the next segment carries it."""
    its = Path(native) / 'iterations'
    if not its.exists() or is_link(its):
        return 0
    done = sorted(p for p in its.iterdir() if (p / 'complete.json').exists())
    behaviour = done[-2] if len(done) >= 2 and lagged(done[-1]) else None
    return sum(reap_iteration(d, opening_log, keep_state=d == behaviour) for d in done[:-1])


def reap_iteration(iteration, opening_log=None, keep_state=False):
    """Deletes one completed iteration's transient bulk; returns the number of files. With `opening_log` (a path:
    an arm with `mull_monitor`) the iteration's one opening line is appended to it first
    (mull_monitor.record_iteration: idempotent, never raises, keeps and deletes nothing else); without it nothing
    else happens. An iteration directory that is a link (or sits in a linked `iterations` directory) is left alone:
    the trainer writes plain directories, and a link could lead the deletion into files of another tree. With
    `keep_state` its full train state (checkpoint and S container) is kept: a lag behaviour predecessor."""
    if is_link(iteration) or is_link(Path(iteration).parent):
        return 0
    if opening_log is not None:
        monitor_module().record_iteration(iteration, opening_log)
    n = 0
    for f in Path(iteration).rglob('*'):
        if keep_state and full_state_file(f):
            continue
        if f.is_file() and not f.is_symlink() and scratch_bulk(f):
            try:
                f.unlink()
                n += 1
            except FileNotFoundError:
                pass
    return n


class Reaper:
    """The reaper thread's position in one scratch segment, so that a tick visits only what changed since the last.

    The trainer completes iterations as the contiguous prefix iterations/000000, 000001, ... (it refuses any other
    layout) and does not write to a completed iteration again. A tick probes for completions past the last one it
    saw and reaps the iterations they released: as with `reap`, every completed iteration but the newest, so the
    newest and in-flight iterations are never touched. An iteration counts as reaped only once its deletion has
    returned, so after an error it is visited again, by a later tick or by persist's full pass. A gap in the prefix
    stops the probe, and a tick then reaps less than `reap` would, never more. Each run_reaped starts a new Reaper at
    iteration 0, so a driver start, a resumed trainer or the next segment rescans the whole completed prefix.

    With `lag` (the segment's config names `collection_policy_lag_v1`; run_reaped passes it) the second newest
    completed iteration keeps its full state when it is reaped (`held`), and the state goes at the first tick after
    a newer completion, as `reap` keeps and deletes it. A tick reads no receipt for it."""

    def __init__(self, native, opening_log=None, lag=False):
        self.iterations = Path(native) / 'iterations'
        self.opening_log = opening_log  # reap_iteration's: set only for an arm with `mull_monitor`
        self.completed = 0  # iterations below this have complete.json
        self.reaped = 0  # iterations below this have had their bulk deleted
        self.lag = bool(lag)
        self.held = None  # a reaped iteration whose full state is still kept (the lag's behaviour predecessor)

    def tick(self):
        """Deletes the bulk that completions since the last tick released; returns the number of files."""
        while (self.iterations / f'{self.completed:06d}' / 'complete.json').exists():
            self.completed += 1
        n = 0
        if self.held is not None and self.held < self.completed - 2:
            n += reap_iteration(self.iterations / f'{self.held:06d}', self.opening_log)
            self.held = None
        while self.reaped < self.completed - 1:
            keep = self.lag and self.reaped == self.completed - 2
            n += reap_iteration(self.iterations / f'{self.reaped:06d}', self.opening_log, keep_state=keep)
            if keep:
                self.held = self.reaped
            self.reaped += 1
        return n


def scratch_kept_pins(newest, path_at=Path):
    """The newest complete receipt and its pinned update name the full retained state."""
    if newest is None:
        return {}
    complete = read(path_at(newest / 'complete.json'))
    update = attempt_dir(newest, complete) / 'update'
    update_record = path_at(update / 'update.json')
    digest = complete['update'].get('sha256')
    require(isinstance(digest, str) and re.fullmatch(r'[0-9a-f]{64}', digest),
            f'{update_record} is missing a valid update SHA-256 pin')
    data = update_record.read_bytes()
    require(sha256(data).hexdigest() == digest, f'{update_record} differs from its pin')
    doc = json.loads(data.decode('utf-8'))
    keep = {update / 'checkpoint.json': complete['output_identity']['checkpoint_sha256']}
    state = retention.state_pin(doc)
    if state is not None:
        name = Path(state['path']).name
        require(name not in ('', '.', '..', 'checkpoint.json'), f'invalid S container name in {update}')
        keep[update / name] = state['sha256']
    return keep


def scratch_kept_state(done, path_at=Path):
    """The full states a scratch segment keeps (`scratch_kept_pins`): its newest completed iteration's, and under
    `collection_policy_lag_v1` (the newest receipt names it) the one before it too, the next segment's carry."""
    if not done:
        return {}
    keep = {}
    if len(done) >= 2 and read(path_at(done[-1] / 'complete.json')).get('collection_policy_lag_v1'):
        keep.update(scratch_kept_pins(done[-2], path_at))
    keep.update(scratch_kept_pins(done[-1], path_at))
    return keep


def validate_scratch_stage(stage, *, mounted_cut=None):
    """Authenticate retained state and, for a still-mounted wall cut, match its receipt prefix before unmount."""
    def staged(path, root=stage):
        rel = path.relative_to(root)
        require('..' not in rel.parts and not any(is_link(root / p) for p in (rel, *rel.parents)),
                f'{path} leaves the scratch stage or uses a link')
        return path

    def completed_prefix(root):
        its = staged(root / 'iterations', root)
        done = []
        if its.exists():
            for iteration in sorted(its.iterdir()):
                complete = staged(iteration / 'complete.json', root)
                if complete.exists():
                    require(complete.is_file(), f'invalid completed receipt {complete}')
                    done.append(iteration)
        require([p.name for p in done] == [f'{i:06d}' for i in range(len(done))],
                f'{root} has a noncontiguous completed iteration prefix')
        return done

    try:
        marker = read(staged(stage / PERSIST_MARKER))
        done = completed_prefix(stage)
        if mounted_cut is not None:
            live = completed_prefix(mounted_cut)
            require(not staged(stage / 'completion.json').exists() and len(live) == len(done),
                    f'{stage} differs from the mounted wall cut')
            for source, copy in zip(live, done):
                require((source / 'complete.json').read_bytes() == (copy / 'complete.json').read_bytes(),
                        f'{copy} receipt differs from the mounted wall cut')
        keep = scratch_kept_state(done, staged)
        expected = {staged(path).relative_to(stage).as_posix(): digest for path, digest in keep.items()}
        require(isinstance(marker, dict) and marker.get('kept') == expected,
                f'{stage} marker kept pins differ from its newest completed state (and its lag predecessor)')
        for path, digest in keep.items():
            require(path.is_file() and sha(path) == digest, f'{path} is missing or differs from its pin')
    except (OSError, ValueError, KeyError, IndexError, TypeError, AttributeError) as exc:
        raise Stop(f'{stage} cannot be validated for scratch recovery: {exc}') from exc


def persist(arm, native, cdir):
    """Copies a scratch segment's records and its newest checkpoint to the root's volume and swaps the copy in at
    the segment's path. Returns the bytes copied. Durability order: every copied file and directory entry, then the
    marker (written and fsynced), then the swap. By default each copied file and each directory is fsynced; with the
    arm's `persist_sync: "syncfs"` one syncfs(2) of the root's filesystem replaces those fsyncs, after the last copy
    and before the marker, on a descriptor opened before the first staging write (Linux only). A failed syncfs
    raises before the marker: the unmarked staging copy is discarded and the segment reruns (scratch_settle)."""
    syncfs = arm.get('persist_sync') == 'syncfs'
    native = Path(native)
    require(mounted(native), f'{native} is not a mounted scratch segment')
    target = scratch_dir(arm, cdir, native)
    its = target / 'iterations'
    done = sorted(p for p in its.iterdir() if (p / 'complete.json').exists()) if its.exists() else []
    keep = scratch_kept_state(done)
    if arm.get('mull_monitor'):  # before reap and the copy: the newest iteration's trajectories are dropped unread
        monitor = monitor_module()
        monitor.record_all(target, monitor.opening_log_path(target))
    reap(native)
    tmp = Path(cdir) / f'.{native.name}.persist'
    # persist_sync syncfs: the descriptor on the chain directory (the durable filesystem) is opened before the first
    # staging write and held through the copy, so a writeback error of any copied file reaches its syncfs.
    sync_fd = syncfs_open(cdir) if syncfs else None
    try:
        shutil.rmtree(tmp, ignore_errors=True)
        copied, files = 0, []
        for f in sorted(target.rglob('*')):
            if not f.is_file() or f.is_symlink():
                continue
            rel = f.relative_to(target)
            if scratch_bulk(f) and f not in keep:
                continue
            if rel.parts[:1] == ('iterations',) and len(rel.parts) > 1 and not (
                    target / 'iterations' / rel.parts[1] / 'complete.json').exists():
                continue  # an unfinished iteration (a wall cut): its records are not a boundary
            dst = tmp / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            if f.name in SCRATCH_GZIP:
                dst = dst.with_name(dst.name + '.gz')
                with open(f, 'rb') as src, gzip.open(dst, 'wb', compresslevel=1) as out:
                    shutil.copyfileobj(src, out)
            else:
                shutil.copy2(f, dst)
            if not syncfs:
                fsync_path(dst)
            copied += dst.stat().st_size
            files.append(dst.relative_to(tmp).as_posix())
        for f, digest in keep.items():
            dst = tmp / f.relative_to(target)
            require(dst.exists() and sha(dst) == digest, f'{dst} is missing or differs from its pin')
        tmp.mkdir(parents=True, exist_ok=True)
        if syncfs:
            syncfs_fd(sync_fd, cdir)  # every file and directory entry of the copy is durable before the marker
        else:
            dirs = {tmp} | {q for q in tmp.rglob('*') if q.is_dir()}
            for d in sorted(dirs, key=lambda q: -len(q.parts)):  # every directory entry is durable before the marker
                fsync_path(d)
    finally:
        if sync_fd is not None:
            os.close(sync_fd)
    marker = tmp / PERSIST_MARKER
    marker.write_text(json.dumps({'files': len(files), 'bytes': copied,
                                  'kept': {f.relative_to(target).as_posix(): d for f, d in keep.items()}}) + '\n')
    fsync_path(marker)
    fsync_path(tmp)
    with retention.index_lock(Path(cdir) / 'chain.json'):  # supervise's index scans wait out the swap
        unmount(native)
        os.rename(tmp, native)  # replaces the empty segment directory left by the unmount
        fsync_path(native.parent)
    shutil.rmtree(target, ignore_errors=True)
    return copied


def fsync_path(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def syncfs_open(path):
    """A descriptor on `path` for `syncfs_fd` (Linux only). Linux reports a writeback error to a descriptor only if
    the error happens after that descriptor was opened, so open it before the first write that syncfs must cover
    and keep it open until the syncfs."""
    require(sys.platform.startswith('linux'), 'persist_sync syncfs needs Linux')
    return os.open(path, os.O_RDONLY)


def syncfs_fd(fd, what):
    """syncfs(2) through libc on `fd` (from `syncfs_open`): every dirty page and inode of its filesystem is written,
    and a writeback error on that filesystem since the descriptor was opened fails the call (OSError)."""
    import ctypes
    import ctypes.util
    libc = ctypes.CDLL(ctypes.util.find_library('c') or 'libc.so.6', use_errno=True)
    if libc.syncfs(fd) != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err), str(what))


def compress_config(config_path):
    """A finished scratch segment's config (regenerable from the pins by `arm_config`) is kept as <name>.gz."""
    path = Path(config_path)
    if not path.exists():
        return 0
    gz = path.with_name(path.name + '.gz')
    with open(path, 'rb') as src, gzip.open(gz.with_name(gz.name + '.tmp'), 'wb', compresslevel=1) as out:
        shutil.copyfileobj(src, out)
    os.replace(gz.with_name(gz.name + '.tmp'), gz)
    path.unlink()
    return gz.stat().st_size


def mounted(native):
    return os.path.ismount(native)


def unmount(native, tries=20):
    for _ in range(tries):
        if not mounted(native):
            break
        r = subprocess.run([shutil.which('umount') or '/bin/umount', str(native)], capture_output=True)
        if r.returncode != 0:
            time.sleep(0.5)  # EBUSY while a reader holds a file open: retry
    require(not mounted(native) and Path(native).is_dir() and not any(Path(native).iterdir()),
            f'{native} is still mounted or not empty after the unmount')


def run_reaped(arm, config_path, deadline, logs, native, follower=None, *, lag_snapshot=None):
    """run_trainer (or the followed trainer's run) with the reaper running beside it in this (the chain's)
    process; returns (code, killed, files reaped)."""
    import threading
    log = monitor_module().opening_log_path(native) if arm.get('mull_monitor') else None
    # collection_policy_lag_v1: the reaper keeps the running update's behaviour state (Reaper).
    lag = Path(config_path).exists() and (lag_snapshot or Lag16Snapshot()).lagged(config_path)
    stop, count, reaper = threading.Event(), [0], Reaper(native, log, lag)

    def loop():
        while not stop.wait(REAP_EVERY):
            count[0] += reaper.tick()
    t = threading.Thread(target=loop, daemon=True)
    t.start()
    try:
        if follower is not None:
            code, killed = follower.run(config_path, deadline)
        else:
            code, killed = run_trainer(arm, config_path, deadline, logs)
    finally:
        stop.set()
        t.join()
    return code, killed, count[0]


def scratch_settle(arm, root, cdir, man, instance=None):
    """First in each driver cycle: finish an interrupted swap (only a staging copy whose marker was written),
    persist an ended scratch segment, and reset an unfinished one (unmounted, its scratch directory removed, so the
    trainer starts it fresh on a new mount). Only the last two segments can be in these states. A finished swap or a
    late persist is a promotion, so it gets the segment's commit line (module docstring, "Durable throughput")."""
    segs = man['segments']
    for s in range(max(0, len(segs) - 2), len(segs)):
        seg = segs[s]
        native = Path(seg['root'])
        tmp = cdir / f'.{native.name}.persist'
        marker = tmp / PERSIST_MARKER
        # A marked wall cut can be interrupted before unmount. Settle it on this start, or a reset
        # would leave the copy eligible to advance the boundary on a later start under the same STOP.
        staged = tmp.exists()
        on_scratch = staged and mounted(native)
        marked = staged and (marker.exists() or is_link(marker))
        cut = marked and on_scratch and s == len(segs) - 1 and not (native / 'completion.json').exists()
        if cut or (staged and not on_scratch and (not native.exists() or not any(native.iterdir()))):
            if marked:
                validate_scratch_stage(tmp, mounted_cut=native if cut else None)
                if cut:  # the marker may be visible before either sync in persist succeeds
                    fsync_path(marker)
                    fsync_path(tmp)
                with retention.index_lock(cdir / 'chain.json'):
                    if cut:
                        unmount(native)
                    os.rename(tmp, native)
                    fsync_path(native.parent)  # as persist: the rename is durable before the commit names it
                if cut:
                    shutil.rmtree(scratch_dir(arm, cdir, native), ignore_errors=True)
                if guarded(man):  # a guarded chain: its tree again before the commit line and the log
                    carried_trees_unlinked(root, cdir.name)
                record_commit(cdir, man, s, 'scratch-swap', instance)
                log(root, chain=cdir.name, event='scratch-swap-finished', segment=native.name)
            else:
                shutil.rmtree(tmp)  # a copy cut before its marker: the segment reruns
                log(root, chain=cdir.name, event='scratch-staging-discarded', segment=native.name)
        if mounted(native) and (native / 'completion.json').exists():
            t = time.time()
            n = persist(arm, native, cdir)
            if guarded(man):  # a guarded chain: its tree again after the copy, before any further write
                carried_trees_unlinked(root, cdir.name)
            record_commit(cdir, man, s, 'scratch-late', instance, persist_seconds=time.time() - t, persist_bytes=n)
            t = time.time()
            z = compress_config(seg['config']) if seg.get('config') else 0
            record_housekeeping(cdir, s, time.time() - t, config_gz_bytes=z)
            log(root, chain=cdir.name, event='scratch-persist', segment=native.name, bytes=n, late=True,
                config_gz_bytes=z)
    if man['segments']:
        s = len(man['segments']) - 1
        native = Path(man['segments'][s]['root'])
        marker = native / PERSIST_MARKER
        if not mounted(native) and (marker.exists() or is_link(marker)) and \
                not (native / 'completion.json').exists():
            # A driver can stop after the rename but before its commit or END.
            commit_recovered(cdir, man, instance, segment=s)
            boundary, receipt = latest(man, persisted=True)
            write_once(cdir / 'END.json', end_doc(cdir.name, arm['arm'], 'c-wall', boundary, receipt, 'driver',
                                                  recovered=True))
            log(root, chain=cdir.name, event='end', reason='c-wall', boundary=boundary, recovered=True)
            return
        if not (native / 'completion.json').exists() and (mounted(native) or native.exists()):
            had = completed(native)
            unmount(native)  # refuses a non-empty segment directory on the root volume (not a scratch segment)
            shutil.rmtree(scratch_dir(arm, cdir, native), ignore_errors=True)
            log(root, chain=cdir.name, event='scratch-reset', segment=native.name, discarded_iterations=had)


def release_scratch(plan, name, man):
    """An ended chain's in-flight scratch segment (never persisted, past its END) is unmounted and dropped."""
    if not man['segments']:
        return
    native = Path(man['segments'][-1]['root'])
    if mounted(native):
        carried_chain_dir_ok(plan, plan['root'], name)
        require(not plan['chains'][name].get('carry') or man.get('carry'), f'{name}: not its carried manifest')
        arm = read(plan['arms'][plan['chains'][name]['arm']]['file']['path'])
        carried_segment_ok(man, arm, native.parent, native)  # a carried chain: before the unmount and the delete
        unmount(native)
        if arm.get('scratch_root'):
            shutil.rmtree(scratch_dir(arm, native.parent, native), ignore_errors=True)


def scratch_link(arm, cdir, native):
    """The segment's scratch directory bind-mounted over its (empty) directory on the root volume."""
    target = scratch_dir(arm, cdir, native)
    target.mkdir(parents=True, exist_ok=True)
    native = Path(native)
    if mounted(native):
        return
    native.mkdir(parents=True, exist_ok=True)
    require(not any(native.iterdir()), f'{native} is not empty on the root volume; a scratch arm cannot reuse it')
    subprocess.run([shutil.which('mount') or '/bin/mount', '--bind', str(target), str(native)], check=True)
    require(mounted(native), f'{native}: the scratch bind mount did not take')


# ---------------------------------------------------------------- committed boundaries (durable throughput)

def commit_log(cdir):
    return Path(cdir) / COMMIT_LOG


def append_synced(path, row):
    """One JSON line appended and fsynced. A torn last line (an append cut before its newline) first gets its
    newline, so it stays one unreadable line and never joins the new one."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, 'ab') as f:
        retention.terminate(f)
        f.write((json.dumps(row, sort_keys=True) + '\n').encode('utf-8'))
        f.flush()
        os.fsync(f.fileno())
    return row


def ledger_instance(ledger_source):
    """The w5box instance this driver runs in (its ledger source), or None without one."""
    try:
        return read(ledger_source).get('instance')
    except (OSError, TypeError, ValueError, AttributeError):
        return None


def record_commit(cdir, man, s, how, instance=None, **detail):
    """Segment s's commit line, appended only after its records are durable on the root volume (module docstring,
    "Durable throughput"). The time is taken first, when the promotion has just finished. The boundary is the
    segment's last completed iteration (short for a cut or stopped segment), with that boundary's after-state hash
    from its persisted update receipt. A segment with no completed iteration commits nothing (returns None)."""
    unix = time.time()
    seg = man['segments'][s]
    n = completed(seg['root'])
    if not n:
        return None
    it = Path(seg['root']) / 'iterations' / f'{n - 1:06d}'
    update = read(attempt_dir(it, read(it / 'complete.json')) / 'update' / 'update.json')
    return append_synced(commit_log(cdir), dict(
        detail, schema=COMMIT_SCHEMA, event='commit', segment=s, offset=seg['offset'], updates=seg['updates'],
        boundary=seg['offset'] + n, state=update.get('after_state_sha256'), cut=n < seg['updates'], how=how,
        instance=instance, unix=unix))


def record_housekeeping(cdir, s, seconds, **detail):
    """Configuration housekeeping after segment s's commit (its config gzip): reported, not part of the commit."""
    return append_synced(commit_log(cdir), dict(detail, schema=COMMIT_SCHEMA, event='housekeeping', segment=s,
                                                seconds=seconds, unix=time.time()))


def read_commits(cdir):
    """(rows, unreadable): the chain's commit-log lines in file order. An unreadable line is an append that a kill or
    a crash cut before its fsync, or one still being written; it is counted and skipped, never read as a commit."""
    path = commit_log(cdir)
    if not path.exists():
        return [], 0
    rows, bad = [], 0
    for raw in path.read_bytes().splitlines():
        try:
            row = json.loads(raw)
        except ValueError:
            bad += 1
            continue
        if isinstance(row, dict) and row.get('schema') == COMMIT_SCHEMA:
            rows.append(row)
        else:
            bad += 1
    return rows, bad


COMMIT_KEYS = ('offset', 'updates', 'boundary', 'state')  # what repeated observations of a segment must agree on


def commit_index(rows, chain='chain'):
    """({segment: its earliest commit}, repeated observations). Two commits of one segment that disagree on its
    offset, length, boundary or after-state stop: the log contradicts itself."""
    out, repeats = {}, 0
    for r in rows:
        if r.get('event') != 'commit':
            continue
        old = out.get(r['segment'])
        if old is None:
            out[r['segment']] = r
            continue
        repeats += 1
        diff = [k for k in COMMIT_KEYS if old.get(k) != r.get(k)]
        require(not diff, f'{chain}: two commits of segment {r["segment"]} differ in {diff}')
        if r['unix'] < old['unix']:
            out[r['segment']] = r
    return out, repeats


def committed_prefix(by_segment, start=0):
    """The commits of segments 0, 1, ... while each starts at the previous one's boundary (segment 0 at `start`: 0,
    or a carried chain's B): the boundaries that are durable with every boundary before them (a missing segment, or
    a cut one's short boundary, ends it)."""
    prefix, boundary, s = [], start, 0
    while s in by_segment and by_segment[s]['offset'] == boundary:
        prefix.append(by_segment[s])
        boundary = by_segment[s]['boundary']
        s += 1
    return prefix


def committed_through(cdir, start=0):
    """The chain's last boundary durable with all before it, by its commit log (`start` without one: 0, or a carried
    chain's B, which the caller passes; the manifest is not read here, so a throughput poll never holds it open while
    the driver replaces it)."""
    rows, _ = read_commits(cdir)
    prefix = committed_prefix(commit_index(rows, Path(cdir).name)[0], start)
    return prefix[-1]['boundary'] if prefix else start


def verify_unlogged_scratch_boundary(cdir, man, boundary):
    """Check only the selected persisted scratch segment before an external END."""
    if boundary <= carry_start(man):
        return
    s, seg = next((s, seg) for s, seg in reversed(list(enumerate(man['segments']))) if seg['offset'] < boundary)
    root = Path(seg['root'])
    marker = root / PERSIST_MARKER
    if not (marker.exists() or is_link(marker)):
        return
    require(not mounted(root), f'{root} is still mounted, not a persisted boundary')
    rows, _ = read_commits(cdir)
    if not any(row['event'] == 'commit' and row['segment'] == s for row in rows):
        validate_scratch_stage(root)
        fsync_path(root.parent)


def commit_recovered(cdir, man, instance=None, *, segment=None):
    """A driver start's safety net: a durable segment among the manifest's last two (a native segment with
    completion.json, or a persisted scratch copy) without a commit line, left by a driver that stopped between the
    promotion and its line, is committed now as `recovered`. Its time is this driver's, later than the real one, so
    the recovery counts against a measured window, never for it."""
    rows, _ = read_commits(cdir)
    have = {r['segment'] for r in rows if r.get('event') == 'commit'}
    segs = man['segments']
    indexes = (segment,) if segment is not None else range(max(0, len(segs) - 2), len(segs))
    for s in indexes:
        root = Path(segs[s]['root'])
        if s in have or mounted(root):
            continue
        marker = root / PERSIST_MARKER
        if marker.exists() or is_link(marker):
            validate_scratch_stage(root)
            fsync_path(root.parent)  # recovery may have interrupted the sync after rename
        elif not (root / 'completion.json').exists():
            continue
        record_commit(cdir, man, s, 'recovered', instance)


def drive(a):
    arm = load_arm(a.arm_file)
    root = Path(arm['root'])
    cdir = chain_dir(root, a.chain)
    require(arm['arm'] != 'F', 'filler boxes run through `w5box.py fill`, not as chains')
    man_path = cdir / 'chain.json'
    man = read(man_path)
    require(man['chain'] == a.chain and man['arm_name'] == arm['arm'] and man['seed_root'] == a.seed_root,
            'the chain manifest names another chain, arm or seed root')
    require(man['recipe'] == recipe_identity(arm), 'the arm file changes the recipe of this chain')
    require(not (cdir / REPIN_PENDING).exists(), f'{a.chain}: a trainer re-pin is pending (repin end or abort first)')
    why = carried_from_stopped(man)
    require(why is None, f'{a.chain}: {why}')
    if man.get('carry'):
        carried_dirs_apart(man['carry'], a.chain, root, arm.get('scratch_root'))
    if guarded(man):
        carried_trees_unlinked(root, a.chain)
    held = lock(cdir / 'DRIVE.lock')
    require(held is not None, f'{a.chain} already has a driver')
    follower = Follower(arm, cdir, cdir) if arm.get('follow') else None
    try:
        return drive_locked(a, arm, root, cdir, man_path, follower)
    except BaseException:
        if follower is not None:
            follower.abandon()  # an exception (a refused carried tree among them): no write through the tree
        raise
    finally:
        try:
            if follower is not None:
                follower.close()  # STOP for a waiting trainer whenever the driver leaves its loop
        finally:
            unlock(held)


def abandoned(follower):
    """EXIT_STOP for a carried chain whose tree check failed: a followed trainer is killed and nothing is written or
    deleted in the tree (no STOP file, no spool removal)."""
    if follower is not None:
        follower.abandon()
    return EXIT_STOP


def drive_locked(a, arm, root, cdir, man_path, follower=None):
    man = read(man_path)
    if (cdir / 'END.json').exists():
        log(root, chain=a.chain, event='ended-already')
        return 0
    if man['launched_unix'] is None:
        man['launched_unix'] = time.time()
        write(man_path, man)
        log(root, chain=a.chain, event='launched')
    deadline = wall_origin(man) + arm['c_wall_seconds'] if arm['recipe'] == 'C' else None
    waiting = None
    scratch = bool(arm.get('scratch_root'))
    if arm.get('mull_monitor'):
        monitor_module()  # loaded at the driver's start, like every pinned tool file
    instance, recovered = ledger_instance(a.ledger_source), False
    attempts, attempts_of = [], None  # follow: the current segment's process attempts in this driver
    while True:
        if (cdir / 'END.json').exists():
            return 0
        try:  # a guarded chain: its tree and the segments settle may touch are real and its own
            if guarded(man):
                carried_trees_unlinked(root, a.chain)
            for seg in man['segments'][-2:]:
                carried_segment_ok(man, arm, cdir, seg['root'])
        except Stop as exc:  # the tree itself is suspect: stop without writing to any of its files
            print(f'stop: {exc}', file=sys.stderr, flush=True)
            return abandoned(follower)
        if scratch:  # before the wall, STOP and guard checks: an END or a boundary only names persisted state
            scratch_settle(arm, root, cdir, man, instance)
            if (cdir / 'END.json').exists():
                return 0
        if not recovered:  # once per driver start, after any settle: a previous driver's missing commit line
            commit_recovered(cdir, man, instance)
            recovered = True
        if stopped(root, cdir):
            log(root, chain=a.chain, event='stop')
            return EXIT_STOP
        first = repin_first_hold(man, cdir)  # None without `repin end --hold-first`: after settle and commit recovery
        if first is not None:
            log(root, chain=a.chain, event='stop', reason=first)
            return EXIT_STOP
        hold = carried_from_stopped(man)  # None unless carried: before every segment, the old chain must stay held
        if guarded(man):
            try:
                if man.get('carry'):
                    carried_dirs_apart(man['carry'], a.chain, root, arm.get('scratch_root'))
                carried_trees_unlinked(root, a.chain)
            except Stop as exc:  # the tree itself is suspect: stop without writing to any of its files
                print(f'stop: {exc}', file=sys.stderr, flush=True)
                return abandoned(follower)
        if hold is not None:
            log(root, chain=a.chain, event='stop', reason=hold)
            return EXIT_STOP
        if deadline is not None and time.time() >= deadline:
            boundary, receipt = latest(man)
            write_once(cdir / 'END.json', end_doc(a.chain, arm['arm'], 'c-wall', boundary, receipt, 'driver'))
            log(root, chain=a.chain, event='end', reason='c-wall', boundary=boundary)
            return 0
        if reached_stop(man, a.ledger_source):  # a stop at a segment's last update, or a restart past it
            return end_at_stop(a, arm, root, cdir, man)
        ok, why, poll = guard_admit(root, cdir, a.chain)
        if not ok:
            if waiting is None:
                waiting = time.time()
                log(root, chain=a.chain, event='guard-wait', reason=why)
            if time.time() - waiting >= GUARD_WAIT:
                log(root, chain=a.chain, event='no-room', reason=why)
                return EXIT_ROOM
            time.sleep(poll)
            continue
        waiting = None
        snapshot = Lag16Snapshot() if scratch and arm['segment_updates'] == 16 else None
        s, path, native = current_segment(arm, man, man_path, a.ledger_source, lag_snapshot=snapshot)
        carried_segment_ok(man, arm, cdir, native)  # a carried chain: before the mount, quarantine and run
        if scratch:
            scratch_link(arm, cdir, native)
        moved = quarantine(native, cdir)
        log(root, chain=a.chain, event='segment', segment=s, config=pin(path), moved=moved)
        if follower is not None:
            if attempts_of != s:
                attempts, attempts_of = [], s
            first = completed(native)  # the iterations this attempt finds complete (none after a scratch reset)
        if scratch:
            options = {} if follower is None else {'follower': follower}
            if snapshot is not None:
                options['lag_snapshot'] = snapshot
            code, killed, reaped = run_reaped(arm, path, deadline, cdir, native, **options)
        elif follower is not None:
            code, killed = follower.run(path, deadline)
        else:
            code, killed = run_trainer(arm, path, deadline, cdir)
        followed = {}  # absent without follow: commit lines and log rows unchanged
        if follower is not None:
            attempts.append(dict(follower.detail(), trainer_from_iteration=first))
            # The segment's process attempts in this driver, in order: iteration i's receipt was written by the last
            # attempt whose trainer_from_iteration is at most i (an earlier driver's process when i is below the
            # first one's); driver_process_cpu_seconds differences only within one attempt.
            followed = dict(attempts[-1], trainer_attempts=list(attempts))
        if not carried_tree_held(man, root, a.chain):  # a carried chain: its tree again before any write
            return abandoned(follower)
        if (native / 'completion.json').exists():
            if scratch:
                t = time.time()
                carried_segment_ok(man, arm, cdir, native)  # a carried chain: again, right before the copy
                n = persist(arm, native, cdir)
                if not carried_tree_held(man, root, a.chain):  # and after the copy, before its commit line
                    return abandoned(follower)
                record_commit(cdir, man, s, 'scratch', instance, persist_seconds=time.time() - t, persist_bytes=n,
                              **followed)
                t = time.time()
                z = compress_config(path)
                record_housekeeping(cdir, s, time.time() - t, config_gz_bytes=z)
                log(root, chain=a.chain, event='scratch-persist', segment=native.name, bytes=n, reaped=reaped,
                    config_gz_bytes=z)
            else:
                record_commit(cdir, man, s, 'native', instance, **followed)  # every receipt is published durably
            log(root, chain=a.chain, event='segment-done', segment=s, **followed)
            continue
        if follower is not None and follower.handed and not killed and code > 0:
            # A handed segment that a waiting trainer refused (nothing of it ran) or crashed in: rerun it in a new
            # process through the loop's top, as a driver start would (module section "followed trainer").
            refused = code == FOLLOW_REFUSED
            log(root, chain=a.chain, event='follow-fallback', segment=s, exit=code, refused=refused, **followed)
            if refused:
                follower.close()
                follower = None  # the remaining segments run in plain processes
            continue
        if scratch and killed:  # the C wall: the cut segment's records and newest checkpoint are kept
            t = time.time()
            carried_segment_ok(man, arm, cdir, native)  # a carried chain: again, right before the copy
            n = persist(arm, native, cdir)
            if not carried_tree_held(man, root, a.chain):
                return abandoned(follower)
            record_commit(cdir, man, s, 'scratch-cut', instance, persist_seconds=time.time() - t, persist_bytes=n,
                          **followed)
            log(root, chain=a.chain, event='scratch-persist', segment=native.name, bytes=n, reaped=reaped, cut=True)
        elif killed:
            record_commit(cdir, man, s, 'native-cut', instance, **followed)
        boundary, receipt = latest(man)
        if killed:
            write_once(cdir / 'END.json', end_doc(a.chain, arm['arm'], 'c-wall', boundary, receipt, 'driver'))
            log(root, chain=a.chain, event='end', reason='c-wall', boundary=boundary)
            return 0
        if code == 0 and reached_stop(man, a.ledger_source):
            record_commit(cdir, man, s, 'native-stop', instance, **followed)
            return end_at_stop(a, arm, root, cdir, man)
        write(cdir / 'FAILURE.json', {'segment': s, 'exit': code, 'boundary': boundary, 'unix': time.time()})
        log(root, chain=a.chain, event='segment-failed', segment=s, exit=code, boundary=boundary)
        return EXIT_FAILED


def run_filler(arm, out_root, seed_root, stop_check):
    """C-recipe RT1 from the C parent at update 0, unmeasured and discarded: earlier runs in `out_root` are
    removed, and each finished segment's predecessor is deleted (the rolling hot set is the live segment and its
    source). Under `collection_policy_lag_v1` each continuation carries the lag; with one-update segments the
    carry lies in the segment before the source's, which then goes one segment later."""
    out_root = Path(out_root)
    out_root.mkdir(parents=True, exist_ok=True)
    for old in out_root.glob('run-*'):
        if old.is_dir() and not is_link(old):
            shutil.rmtree(old)
    run = out_root / f'run-{time.strftime("%Y%m%dT%H%M%S")}-{os.getpid()}'
    length = arm['segment_updates']
    s = 0
    while True:
        if stop_check():
            return EXIT_STOP
        native = run / f'seg-{s:05d}'
        source = next_source(run / f'seg-{s - 1:05d}') if s else None
        carry = next_carry(run / f'seg-{s - 1:05d}') if s else None
        path = run / 'segments' / f'seg-{s:05d}.json'
        cfg = arm_config(arm, seed_root, s * length, length, native, source, carry=carry)
        write(path, cfg)
        code, _ = run_trainer(arm, path, None, run)
        if not (native / 'completion.json').exists():
            return code or 1
        gone = s - 2 if cfg.get('collection_policy_lag_v1') and length == 1 else s - 1
        if gone >= 0 and s:
            shutil.rmtree(run / f'seg-{gone:05d}')
        s += 1


def filler(a):
    arm = load_arm(a.arm_file)
    require(arm['arm'] == 'F', 'the paused-box filler runs arm F')
    return run_filler(arm, Path(arm['root']) / 'fillers' / f'slot{a.slot}', a.seed_root, lambda: False)


# ---------------------------------------------------------------- run, end

def w5box_plan(plan, name):
    return plan['arms'][plan['chains'][name]['arm']]['w5box_plan']['path']


def run(a):
    plan = load_plan(a.plan)
    require(a.chain in plan['chains'], f'the plan has no chain {a.chain}')
    root = Path(plan['root'])
    c = plan['chains'][a.chain]
    carried_chain_dir_ok(plan, root, a.chain)  # a carried chain: its directory and manifest before anything else
    require(c['arm'] in MEASURED, f'{a.chain} is a filler box: supervise runs it through `w5box.py fill`')
    require((root / 'plan' / plan['label'] / 'LAUNCHED.json').exists(),
            'launch the stage first (`chains.py launch`): its chains then start held until every box is occupied')
    waiting = [f['slot'] for f in plan['chains'].values()
               if f['arm'] == 'F' and not fill_ready(root, f['slot'], fill_stop(plan))]
    require(not waiting, f'filler boxes {waiting} hold no verified filler yet (supervise starts them)')
    require(read_end(root, a.chain) is None, f'{a.chain} has ended')
    require(not oom_closed(root, a.chain), f'{a.chain} was OOM-killed: a chain failure (section 2.1)')
    require(not stopped(root, chain_dir(root, a.chain)), 'a STOP file is present')
    require(not (chain_dir(root, a.chain) / REPIN_PENDING).exists(),
            f'{a.chain}: a trainer re-pin is pending (repin end or abort first)')
    if c.get('repin'):  # a re-pinned chain's plan entry names its request: absent otherwise, nothing more is read
        first = repin_first_hold(read(chain_dir(root, a.chain) / 'chain.json'), chain_dir(root, a.chain))
        require(first is None, first)
    if c.get('carry'):  # absent otherwise: an ordinary run reads nothing more than before
        why = carried_from_stopped(read(chain_dir(root, a.chain) / 'chain.json'))
        require(why is None, f'{a.chain}: {why}')
    for p in plan['pairs'].values():
        if p['X'] == a.chain and p['c_external']:
            require(read_end(root, p['C']) is not None, f'the partner {p["C"]} has not ended')
    cmd = [sys.executable, str(HERE / 'w5box.py'), 'run', '--plan', w5box_plan(plan, a.chain), '--chain', a.chain]
    if a.qualification:
        cmd += ['--qualification', a.qualification, '--max-wall-seconds', str(a.max_wall_seconds)]
    if a.accept_lower_bound:
        cmd += ['--accept-lower-bound', a.accept_lower_bound]
    log(root, chain=a.chain, event='run', cmd=cmd)
    code = subprocess.call(cmd)
    carried_chain_dir_ok(plan, root, a.chain)  # a carried chain: again, before its log, END read or END write
    log(root, chain=a.chain, event='run-exit', exit=code)
    if read_end(root, a.chain) is not None:
        release_scratch(plan, a.chain, read(chain_dir(root, a.chain) / 'chain.json'))  # the box's driver is gone
        return 0
    if code == w5box.EXIT_OOM and c['arm'] in MEASURED:
        carried_chain_dir_ok(plan, root, a.chain)  # again, before the END write
        cdir = chain_dir(root, a.chain)
        man = read(cdir / 'chain.json')
        boundary, receipt = latest(man, persisted=True)
        verify_unlogged_scratch_boundary(cdir, man, boundary)
        write_once(cdir / 'END.json',
                   end_doc(a.chain, c['arm'], 'chain-failure', boundary, receipt, 'run', cause='oom kill'))
        release_scratch(plan, a.chain, man)
    return code


def request(plan, name, what, payload=None):
    """A w5box control request (`pause --now`, `resume --payload`, `kill`) through its own command line."""
    argv = [what, '--plan', w5box_plan(plan, name), '--chain', name]
    if what == 'pause':
        argv.append('--now')
    if payload is not None:
        argv += ['--payload', json.dumps(payload)]
    code = w5box.main(argv)
    log(plan['root'], chain=name, event=f'w5box-{what}', payload=payload, exit=code)
    require(code == 0, f'w5box {what} for {name} exited {code}')
    return code


def ledger_path(root, name):
    return Path(root) / 'state' / name / 'ledger.jsonl'


def live(root, name):
    path = ledger_path(root, name)
    return path.exists() and w5box.Ledger(path).summary()['open'] is not None


def end_cmd(a):
    plan = load_plan(a.plan, check=False)
    require(a.chain in plan['chains'] and plan['chains'][a.chain]['arm'] in MEASURED, 'not a measured chain')
    root = Path(plan['root'])
    carried_chain_dir_ok(plan, root, a.chain)
    cdir = chain_dir(root, a.chain)
    existing = read_end(root, a.chain)
    if existing is not None:
        print(json.dumps(existing, indent=1))
        return 1
    man = read(cdir / 'chain.json')
    if a.boundary is None:
        boundary, receipt = latest(man, persisted=True)
    else:
        top, _ = latest(man, persisted=True, read_receipt=False)
        boundary, start = a.boundary, carry_start(man)
        require(start <= boundary <= top, f'boundary must be {start} to {top}')
        receipt = receipt_at(man, boundary) if boundary > start else None
    verify_unlogged_scratch_boundary(cdir, man, boundary)
    doc = end_doc(a.chain, plan['chains'][a.chain]['arm'], 'operator', boundary, receipt, 'operator',
                  note=a.reason)
    if not write_once(cdir / 'END.json', doc):
        print(json.dumps(read_end(root, a.chain), indent=1))
        return 1
    if live(root, a.chain):
        request(plan, a.chain, 'kill')
    print(json.dumps(doc, indent=1))
    return 0


# ---------------------------------------------------------------- supervise

LIVE_STALE = 30.0  # w5box rewrites an instance's live.json every 5 s while its supervisor runs


def running_intervals(records, now, state=None, evidence=None):
    """Open w5box instances minus the chain's own paused intervals, as (start, end) wall intervals. A chain's driver
    outlives a dead supervisor, so an instance that w5box closed by recovery, or an open one whose live.json is
    stale, ends at its last evidence of execution: the later of its last live reading and its last update receipt
    (`evidence`: instance to unix seconds), else its start."""
    def last_seen(instance, start, default):
        seen = [start]
        path = Path(state) / f'instance-{instance:04d}' / 'live.json' if state is not None else None
        if path is not None and path.exists():
            seen.append(read(path)['unix'])
        if evidence and instance in evidence:
            seen.append(evidence[instance])
        return min(max(seen), default)

    out, opened, start, instance = [], False, None, None
    for r in records:
        event, t = r['event'], r['unix']
        if event == 'open':
            opened, start, instance = True, t, r.get('instance')
        elif event == 'pause' and start is not None:
            out.append((start, t))
            start = None
        elif event == 'resume' and opened and start is None:
            start = t
        elif event == 'close':
            if start is not None:  # a recovery that stopped a running chain: it ran until that close
                end = last_seen(instance, start, t) if r.get('recovered') and not r.get('killed_running') else t
                out.append((start, max(start, end)))
            opened, start = False, None
    if start is not None:
        end = now
        live_path = Path(state) / f'instance-{instance:04d}' / 'live.json' if state is not None and \
            instance is not None else None
        if live_path is not None and (not live_path.exists() or now - read(live_path)['unix'] > LIVE_STALE):
            end = last_seen(instance, start, now)
        out.append((start, max(start, end)))
    return out


def frozen_intervals(root, now):
    """Wall intervals in which w5box's node enforcement held the node's measured chains frozen (amendment A1), from
    its `enforced` events (read without the node lock; a torn last line is ignored)."""
    path = Path(root) / 'state' / 'occupancy.jsonl'
    out, since = [], None
    if not path.exists():
        return out
    for line in path.read_bytes().split(b'\n')[:-1]:
        r = json.loads(line)
        if r.get('event') != 'enforced':
            continue
        if r['frozen'] and since is None:
            since = r['unix']
        elif not r['frozen'] and since is not None:
            out.append((since, r['unix']))
            since = None
    if since is not None:
        out.append((since, now))
    return out


def running_seconds(records, now, frozen=(), state=None, evidence=None):
    """X's own running wall (the cap): its open instances minus its pauses and minus node freezes."""
    total = 0.0
    for a, b in running_intervals(records, now, state, evidence):
        total += b - a
        for fa, fb in frozen:
            total -= max(0.0, min(b, fb) - max(a, fa))
    return total


def valid_records(info):
    end = info['end']
    if end is None or end.get('last_valid_boundary') is None:
        return info['records']
    last = end['last_valid_boundary']
    if isinstance(info['records'], retention.IndexView):  # a view of the same records, from the compact fields
        return info['records'].where('boundary', lambda b: b <= last)
    return [r for r in info['records'] if r['boundary'] <= last]


def ledger_at(records, boundary):
    columns = retention.fields(records, 'boundary', absent='raise')
    if columns is not None:  # an IndexCache view: only the record found is parsed
        for j, b in enumerate(columns[0]):
            if b == boundary:
                return records[j]['ledger_usec']
        raise StopIteration
    return next(r['ledger_usec'] for r in records if r['boundary'] == boundary)


def index_cache(caches, path):
    """The chain's `retention.IndexCache` kept across supervise cycles (None: read the index file whole)."""
    if caches is None:
        return None
    key = Path(path).as_posix()
    if key not in caches:
        caches[key] = retention.IndexCache(path)
    return caches[key]


def chain_index(path, caches=None):
    cache = index_cache(caches, path)
    return retention.index(path) if cache is None else cache.refresh()


def chain_info(root, name, caches=None):
    path = chain_dir(root, name) / 'chain.json'
    end = read_end(root, name)  # before the index: an ended chain's index is final
    chain, records = chain_index(path, caches)
    state = Path(root) / 'state' / name
    return {'name': name, 'path': path, 'chain': chain, 'records': records, 'end': end, 'live': live(root, name),
            'paused': (state / 'paused.json').exists(), 'state': state,
            'stop_at': (read(state / 'ledger-source.json').get('stop_at_usec')
                        if (state / 'ledger-source.json').exists() else None),
            'ledger': w5box.Ledger(ledger_path(root, name)).records() if ledger_path(root, name).exists() else []}


def protected_paths(info, boundaries):
    """The files of the given boundaries' full states and, under `collection_policy_lag_v1`, of their behaviour
    predecessors when the chain's pinned arm says so or cannot be checked (retention.arm_lag)."""
    boundaries = set(boundaries)
    lag = 'chain' in info and retention.arm_lag(info['chain']) != retention.LAG_PLAIN
    boundaries |= retention.behaviour_predecessors(boundaries, lag)
    if lag and 'path' in info:  # a weights snapshot is an endpoint select can choose: its predecessor stays too
        boundaries |= retention.behaviour_predecessors(retention.snapshots(info['path']), lag)
    out = set()
    records = info['records']
    columns = retention.fields(records, 'boundary', absent='raise')
    if columns is not None:  # an IndexCache view: only the protected records are parsed
        records = [records[j] for j, b in enumerate(columns[0]) if b in boundaries]
    for r in records:
        if r['boundary'] in boundaries:
            out |= {p['path'] for p in retention.record_parts(r)}
    return out


def look(info, r_nom):
    """The 50% R_nom look boundary, recorded once (its checkpoint is protected from every prune)."""
    path = info['path'].parent / 'LOOK.json'
    if path.exists():
        return read(path)
    if r_nom is None:
        return None
    target = LOOK_FRACTION * r_nom
    hit = retention.first_at_or_past(info['records'], target)
    if hit is None:
        return None
    doc = {'boundary': hit['boundary'], 'ledger_usec': hit['ledger_usec'], 'target_usec': target,
           'after_state_sha256': hit['after_state_sha256'], 'checkpoint': hit['checkpoint'], 'state': hit.get('state'),
           'intact': retention.state_intact(hit['checkpoint'], hit.get('state'))}
    write_once(path, doc)
    return doc


def end_x(plan, x, reason, **detail):
    """Ends X (once) and asks w5box to kill a live instance; a kill that does not land is retried every cycle."""
    top = x['records'][-1] if x['records'] else None
    doc = end_doc(x['name'], plan['chains'][x['name']]['arm'], reason, None, None, 'supervise', **detail)
    doc['ledger_usec'] = top and top['ledger_usec']
    if write_once(x['path'].parent / 'END.json', doc) and x['live']:
        request(plan, x['name'], 'kill')


def pair_decide(plan, info_c, info_x, st, now, budget):
    """Before both chains end: the section 2.2 actions for X."""
    root = Path(plan['root'])
    x, c = info_x, info_c
    c_valid = valid_records(c)
    c_ended = c['end'] is not None
    evidence = {}
    columns = retention.fields(x['records'], 'instance', 'unix_seconds')
    pairs = zip(*columns) if columns is not None else (
        (rec.get('instance'), rec.get('unix_seconds')) for rec in x['records'])
    for instance, unix in pairs:
        if instance is not None and unix is not None:
            evidence[instance] = max(evidence.get(instance, 0), unix)
    running = running_seconds(x['ledger'], now, frozen_intervals(root, now), x['state'], evidence)
    x_cap = float(x['chain'].get('x_cap_seconds', retention.X_CAP_SECONDS))
    if c_ended:  # R_i is final once C's instance has closed
        r = r_i(root, c)
        if r is None:
            return {'action': 'wait-for-c-close', 'x_running_seconds': running}
        if r == 0:  # C ended early before its first update: X's endpoint is its parent
            end_x(plan, x, 'c-failed-before-update')
            return {'action': 'stop', 'why': 'C ended before its first update'}
        c_valid = [dict(c_valid[-1] if c_valid else {'boundary': 0}, ledger_usec=r)]
    if not c_valid:  # C has no ledger yet: no projection, but the X cap still holds
        if running >= x_cap:
            end_x(plan, x, 'x-cap', x_running_seconds=running)
            return {'action': 'stop_under_budget', 'x_running_seconds': running}
        return {'action': 'wait-for-c', 'x_running_seconds': running}
    made = retention.snapshots(x['path'])
    size = max(s['bytes'] for s in made.values()) if made else st.get('probe_bytes')
    out = retention.decide(x['chain'], x['records'], c['chain'], c_valid, c_ended, running, now, size)
    if size is None and out['action'] == 'run' and 'snapshot_fits' in out:
        # The probe's temporary snapshot is cut from a full state and is smaller than it: reserved at twice the
        # largest full state on disk among the latest boundaries, and returned once the probe file is gone.
        bound = 2 * max([Path(p['path']).stat().st_size for r in x['records'][-65:] for p in retention.record_parts(r)
                         if Path(p['path']).exists()] or [0])
        if bound and budget['headroom'] >= bound:
            spend(budget, bound)
            size = retention.probe_snapshot_bytes(x['records'], plan['container_tool']['path'])
            spend(budget, -bound)
            st['probe_bytes'] = size
            out = retention.decide(x['chain'], x['records'], c['chain'], c_valid, c_ended, running, now, size)
    out['x_running_seconds'] = running
    action = out['action']
    control = x['state'] / 'control'
    if action == 'snapshot' and st.get('snapshot_from') is None:
        rhat = out['projection']['r_hat_usec']
        st['snapshot_from'] = retention.first_at_or_past(x['records'], retention.SNAPSHOT_TRIGGER * rhat)['boundary']
        st['snapshot_window'] = {'r_hat_usec': rhat, 'snapshot_bytes': size,
                                 'projected_updates': out.get('snapshot_window_updates')}
    # Once open, the window stays open while R_i is not final, up to 30 GB of snapshots per chain: each cycle cuts
    # at most as many as the remaining bytes allow at the measured snapshot size.
    if action == 'pause' and x['live'] and not x['paused'] and not (control / 'pause.now').exists():
        request(plan, x['name'], 'pause', {'reason': '1.10 R-hat', 'r_hat_usec': out['projection']['r_hat_usec']})
    elif action == 'resume_to':
        r = int(out['stop_at_usec'])
        if not x['live']:
            out['note'] = 'X has no open instance: start it with `run`'
        elif x['paused']:
            if not (control / 'resume.request').exists():
                request(plan, x['name'], 'resume', {'stop_at_usec': r})
        elif x['stop_at'] != r and not (control / 'pause.now').exists():
            request(plan, x['name'], 'pause', {'reason': 'install stop_at_usec = R_i'})
    elif action in ('select', 'stop_under_budget'):
        end_x(plan, x, 'reached-r' if action == 'select' else 'x-cap', r_usec=out.get('r_usec'),
              x_running_seconds=running)
    # Snapshots are cut by the cycle after every pair's requests (a snapshot backlog never delays a pause or END).
    st['snapshotting'] = st.get('snapshot_from') is not None and not c_ended and not st.get('snapshot_capped')
    st['snapshot_size'] = size
    log(root, chain=x['name'], event='decide', action=action, x_ledger_usec=out.get('x_ledger_usec'),
        r_usec=out.get('r_usec'))
    return out


SNAPSHOT_MARGIN = 1.05  # a weights-only container's size varies only by its metadata


def cut_snapshots(plan, x, st, size, budget, cache=None):
    """Weights-only snapshots one at a time, each reserved first at the largest size seen plus a margin and
    reconciled with its actual bytes, while the chain's snapshots stay within 30 GB and the cycle's guard budget
    holds one more. A snapshot file left without its index record (a supervise that died mid-cut) is regenerable
    and is removed first."""
    chain = retention.load_chain(x['path'])
    directory = retention.snapshot_dir(x['path'], chain)
    index_file = retention.snapshot_index_path(x['path'])
    def key(path):
        return os.path.normcase(str(Path(path).resolve()))
    indexed = {key(json.loads(line)['path']) for line in index_file.read_text(encoding='utf-8').splitlines() if line} \
        if index_file.exists() else set()
    for orphan in sorted(directory.glob('b*.weights')) if directory.exists() else []:
        if key(orphan) not in indexed:
            orphan.unlink()
            retention.touch_segments([orphan])
            log(plan['root'], chain=x['name'], event='snapshot-orphan-removed', path=orphan.as_posix())
    have = retention.snapshots(x['path'])
    total = sum(v['bytes'] for v in have.values())
    est = int(max([size] + [v['bytes'] for v in have.values()]) * SNAPSHOT_MARGIN) + 1
    made = 0
    while True:
        if total + est > retention.SNAPSHOT_CAP_BYTES:
            st['snapshot_capped'] = True
            break
        if budget['headroom'] < est:
            break
        spend(budget, est)
        new = retention.snapshot(x['path'], plan['container_tool']['path'], st['snapshot_from'], max_new=1,
                                 cache=cache)
        if not new:
            spend(budget, -est)
            break
        spend(budget, new[0]['bytes'] - est)
        total += new[0]['bytes']
        est = max(est, int(new[0]['bytes'] * SNAPSHOT_MARGIN) + 1)
        made += 1
    return made


def load_budget(root):
    """The cycle's byte budget: the last ok verdict's headroom less what earlier cycles already spent from that
    verdict (GUARD-SPENT.json, written before each spend, so a supervise restart cannot spend it again)."""
    root = Path(root)
    verdict = read(root / 'GUARD.json') if (root / 'GUARD.json').exists() else {}
    path = root / 'GUARD-SPENT.json'
    spent = read(path).get('spent', 0) if path.exists() and read(path).get('id') == verdict.get('id') else 0
    headroom = verdict.get('headroom', 0) if verdict.get('ok') else 0
    return {'id': verdict.get('id'), 'headroom': headroom - spent, 'spent': spent, 'path': path}


def spend(budget, amount):
    budget['headroom'] -= amount
    budget['spent'] = budget.get('spent', 0) + amount
    if budget.get('path'):
        write(budget['path'], {'id': budget['id'], 'spent': budget['spent']})


def launch_replay(plan, plan_path, rdir, arm, budget):
    """Starts `_replay` detached once the cycle's budget (the last guard verdict's headroom, less the replays this
    cycle has already started) holds its bytes; every later verdict reserves it until its receipt."""
    held = lock(rdir / 'REPLAY.lock')
    if held is None:
        return 'running'
    unlock(held)
    launched = rdir / 'LAUNCHED.json'
    if launched.exists() and time.time() - read(launched)['unix'] < REPLAY_START_GRACE:
        return 'starting'
    need = read(rdir / 'spec.json')['replay']['updates'] * plan['arms'][arm]['bytes_per_update']
    if budget['headroom'] < need:
        return f'waiting for {need} bytes of guard headroom'
    spend(budget, need)
    kwargs = {'creationflags': subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == 'nt' else \
        {'start_new_session': True}
    with open(rdir / 'replay.log', 'ab') as out:
        subprocess.Popen([sys.executable, str(HERE / 'chains.py'), '_replay', '--plan', str(plan_path), '--dir',
                          str(rdir)], stdout=out, stderr=out, stdin=subprocess.DEVNULL, **kwargs)
    write(launched, {'unix': time.time()})
    return 'launched'


REPLAY_CHAIN = 'CHAIN.json'  # a staged endpoint replay's chain: its manifest path and digest at staging


def replay_chain_ok(rdir):
    """Before a detached replay takes its lock: the chain it was staged for (REPLAY_CHAIN, else the chain directory
    holding `replay/`) is unchanged and its pinned arm is plain (retention.arm_lag); refuses otherwise."""
    rdir = Path(rdir)
    man_path = rdir.parent.parent / 'chain.json'
    bound = rdir / REPLAY_CHAIN
    if bound.exists():  # one read of the manifest: the bytes digested are the bytes that decide the arm
        doc = read(bound)
        try:
            with open(man_path, 'rb') as f:
                data = f.read()
        except OSError:
            raise Stop(f'{rdir}: the chain this replay was staged for has no readable manifest')
        require(Path(doc['path']).as_posix() == man_path.as_posix() and sha256(data).hexdigest() == doc['sha256'],
                f'{rdir}: the chain changed since this replay was staged')
        status = retention.arm_lag(json.loads(data.decode('utf-8')))
    else:  # an unbound (legacy) replay: a folder under no chain manifest has no arm (plain, as main runs it)
        status = retention.manifest_arm_lag(man_path) if man_path.exists() else retention.LAG_PLAIN
    if status != retention.LAG_PLAIN:
        raise SystemExit(f'{retention.LAG_REPLAY_REFUSED} (the staged replay {rdir.name})')


def replay_cmd(a):
    plan = load_plan(a.plan)
    rdir = Path(a.dir)
    replay_chain_ok(rdir)  # read-only, before the lock and anything the replay writes
    if any(guarded_entry(c) for c in plan['chains'].values()):  # a guarded plan: its trees and the replay folder
        carried_plan_ok(plan)
        absolute = os.path.abspath(rdir)
        require(os.path.realpath(absolute) == absolute, f'{rdir} is a link or lies under one')
        for dirpath, dirnames, filenames in os.walk(rdir, followlinks=False):
            for entry in dirnames + filenames:
                require(not os.path.islink(os.path.join(dirpath, entry)),
                        f'{os.path.join(dirpath, entry)} is a link in a carried plan\'s replay folder')
    held = lock(rdir / 'REPLAY.lock')
    require(held is not None, 'a replay is already running here')
    try:
        quarantine(rdir / 'native', rdir)
        arm = {'trainer': plan['trainer'], 'root': plan['root']}
        code, _ = run_trainer(arm, rdir / 'config.json', None, rdir)
        write(rdir / 'EXIT.json', {'exit': code, 'unix': time.time()})
        return code
    finally:
        unlock(held)


def select_endpoint(plan, plan_path, info, boundary, budget):
    """SELECTED.json for the chain's endpoint (once): its kept checkpoint, its weights-only snapshot, or a verified
    replay. Returns the record, 'pending' or a blocking reason."""
    cdir = info['path'].parent
    sel_path = cdir / 'SELECTED.json'
    if sel_path.exists():
        sel = read(sel_path)
        if sel['boundary'] != boundary:
            return f'{info["name"]} was selected at {sel["boundary"]}'
        if boundary != 0 and retention.arm_lag(info['chain']) != retention.LAG_PLAIN:
            # collection_policy_lag_v1: the endpoint and its predecessor must still be intact; select refuses a
            # replay (and an endpoint without its predecessor) as it would for a fresh selection.
            spec = retention.select(info['chain'], info['records'], ledger_at(info['records'], boundary),
                                    retention.snapshots(info['path']))
            kind = 'weights' if spec.get('weights_snapshot') else 'checkpoint'
            saved = sel.get('spec') or {}
            require(spec['endpoint_boundary'] == boundary and spec['replay'] is None and sel.get('kind') == kind
                    and saved.get('checkpoint') == spec['checkpoint']
                    and saved.get('weights_snapshot') == spec.get('weights_snapshot'),
                    f'{info["name"]}: the saved selection of {boundary} no longer stands')
        return sel
    if boundary == 0:
        write_once(sel_path, {'boundary': 0, 'kind': 'parent'})
        return read(sel_path)
    spec = retention.select(info['chain'], info['records'], ledger_at(info['records'], boundary),
                            retention.snapshots(info['path']))
    require(spec['endpoint_boundary'] == boundary, 'the ledger does not identify the endpoint boundary')
    if spec['replay'] is None:
        kind = 'weights' if spec.get('weights_snapshot') else 'checkpoint'
        write_once(sel_path, {'boundary': boundary, 'kind': kind, 'spec': spec})
        return read(sel_path)
    rdir = cdir / 'replay' / f'b{boundary:09d}'
    if not (rdir / 'spec.json').exists():
        write(rdir / REPLAY_CHAIN, {'path': Path(info['path']).as_posix(), 'sha256': sha(info['path'])})
        write(rdir / 'spec.json', spec)
        write(rdir / 'config.json', retention.replay_config(retention.load_chain(info['path']), spec,
                                                            rdir / 'native'))
    spec = read(rdir / 'spec.json')
    if not (rdir / 'RECEIPT.json').exists():
        if not (rdir / 'EXIT.json').exists():
            return f'pending ({launch_replay(plan, plan_path, rdir, plan["chains"][info["name"]]["arm"], budget)})'
        write(rdir / 'RECEIPT.json', retention.verify_replay(spec, rdir / 'native'))
    receipt = read(rdir / 'RECEIPT.json')
    if not receipt['equal']:
        return f'{info["name"]}: the replay to boundary {boundary} does not reproduce the recorded hashes'
    write_once(sel_path, {'boundary': boundary, 'kind': 'replay', 'spec': spec, 'receipt': receipt})
    return read(sel_path)


def hold_move(root, name, items):
    """Moves each listed file (checked against its pin) into `<root>/hold/<chain>/...` with a move manifest."""
    root = Path(root)
    moved, size = 0, 0
    for item in items:
        p = Path(item['path'])
        if not p.exists():
            continue
        require(not is_link(p) and sha(p) == item['sha256'], f'{p} is a link or differs from its pin')
        require(root.resolve() in p.resolve().parents, f'{p} is outside the W5 root')
        dest = root / 'hold' / name / p.resolve().relative_to(root.resolve())
        dest.parent.mkdir(parents=True, exist_ok=True)
        os.replace(p, dest)
        size += dest.stat().st_size
        with open(root / 'hold' / 'MOVES.jsonl', 'a', encoding='utf-8', newline='\n') as f:
            f.write(json.dumps({'chain': name, 'kind': item.get('kind'), 'boundary': item.get('boundary'),
                                'from': p.as_posix(), 'to': dest.as_posix(), 'sha256': item['sha256'],
                                'bytes': dest.stat().st_size, 'moved_at': time.time()}) + '\n')
        moved += 1
        retention.touch_segments([p, dest])  # finished segments that lost or gained a file are counted again
    return moved, size


def purge_hold(root, hold_days, now):
    """Deletes held files `hold_days` after their move, each checked against its pin and inside the hold folder."""
    root = Path(root)
    moves, purged_path = root / 'hold' / 'MOVES.jsonl', root / 'hold' / 'PURGED.jsonl'
    if not moves.exists():
        return 0
    done = {json.loads(x)['to'] for x in purged_path.read_text(encoding='utf-8').splitlines() if x} \
        if purged_path.exists() else set()
    hold = (root / 'hold').resolve()
    count = 0
    for line in moves.read_text(encoding='utf-8').splitlines():
        row = json.loads(line)
        if row['to'] in done or row['moved_at'] > now - hold_days * 86400:
            continue
        p = Path(row['to'])
        if not p.exists():
            continue
        require(not is_link(p) and hold in p.resolve().parents and sha(p) == row['sha256'],
                f'held file {p} is linked, outside the hold folder or changed')
        p.unlink()
        with open(purged_path, 'a', encoding='utf-8', newline='\n') as f:
            f.write(json.dumps({'to': row['to'], 'sha256': row['sha256'], 'bytes': row['bytes'],
                                'purged_at': time.time()}) + '\n')
        count += 1
    return count


def prune_chain(root, info, sel, look_doc, counter=None):
    """The ARTIFACT-LAW PRUNE manifest (look checkpoints kept) and its moves into the hold folder (once)."""
    cdir = info['path'].parent
    if (cdir / 'PRUNED.json').exists():
        return read(cdir / 'PRUNED.json')
    receipt = sel.get('receipt') if sel['kind'] == 'replay' else None
    man = retention.prune_manifest(info['chain'], info['records'], sel['boundary'], receipt,
                                   retention.snapshots(info['path']))
    if look_doc is not None:
        keep = protected_paths(info, {look_doc['boundary']})
        man['keep']['look_checkpoint'] = [p for p in man['prune'] if p['path'] in keep]
        man['prune'] = [p for p in man['prune'] if p['path'] not in keep]
        man['prune_bytes'] = sum(p['bytes'] for p in man['prune'])
        man['prune_bytes_by_kind'] = {k: sum(p['bytes'] for p in man['prune'] if p['kind'] == k)
                                      for k in ('full', 'weights')}
    write(cdir / 'PRUNE-MANIFEST.json', man)
    if counter is not None:  # the moves leave finished segments: their byte totals are counted again
        counter.invalidate([p['path'] for p in man['prune']])
    moved, size = hold_move(root, info['name'], man['prune'])
    doc = {'manifest': pin(cdir / 'PRUNE-MANIFEST.json'), 'moved': moved, 'bytes': size, 'unix': time.time()}
    write(cdir / 'PRUNED.json', doc)
    return doc


def end_reason(root, info):
    """The chain's END reason, unless w5box recorded an OOM close: then it is a chain failure (section 2.1)."""
    return 'chain-failure' if oom_closed(root, info['name']) else info['end']['reason']


def r_i(root, c):
    """Section 2.2: a C chain that ended at its wall gives R_i = its final ledger value, the closed total of its
    w5box ledger once every instance has closed (the CPU of an update cut at the wall included); a C chain that
    ended early gives the ledger at its last valid checkpoint (0 before its first update). None while C's END is
    written but its instance is still open."""
    c_valid = valid_records(c)
    if end_reason(root, c) != 'c-wall':
        return c_valid[-1]['ledger_usec'] if c_valid else 0
    path = ledger_path(root, c['name'])
    summary = w5box.Ledger(path).summary() if path.exists() else None
    if summary is None or summary['open'] is not None:
        return None
    return max(summary['closed_total_usec'], c_valid[-1]['ledger_usec'] if c_valid else 0)


def external_partner_ok(pair, c_chain):
    """An external C partner (Stage 1b) is finalized only under the arm decision recorded when the plan admitted
    it (`c_arm_lag`): that decision is plain (or absent), the recheck through the recorded pins
    (retention.arm_lag_recorded) gives it again, and the partner's current manifest (`c_chain`, the one the
    finalization reads) pins exactly the recorded arm, path and digest (or none, as recorded). A plan without the
    record is refused. Read-only."""
    record = pair.get('c_arm_lag')
    require(record is not None, f'{pair["C"]}: the plan has no arm record for this external partner: plan again')
    now = retention.arm_lag_recorded(record)
    require(record['status'] == retention.LAG_PLAIN and now == retention.LAG_PLAIN,
            f'{pair["C"]}: the external partner\'s arm was {record["status"]} when planned, now {now}; Stage 1b with '
            'a lag or unverifiable partner is not supported in this version')
    require('pin' in record and c_chain.get('arm_file') == record['pin'],
            f'{pair["C"]}: the external partner\'s manifest pins another arm than the plan recorded: plan again')


def pair_finalize(plan, plan_path, c, x, st, looks, budget, counter=None):
    """Both chains ended and closed: endpoints, selection (replays), PRUNE."""
    c_valid, x_valid = valid_records(c), valid_records(x)
    r = r_i(plan['root'], c)
    require(r is not None, f'{c["name"]} has not closed')
    c_b = c_valid[-1]['boundary'] if c_valid else 0
    c_reason, x_reason = end_reason(plan['root'], c), end_reason(plan['root'], x)
    under = []
    if c_reason != 'c-wall':
        under.append(f'C ended early ({c_reason}): R_i is the ledger at its last valid boundary')
    last = x_valid[-1]['boundary'] if x_valid else 0
    if r == 0:  # C ended early before its first update: R_i = 0, reached at X's boundary 0 (its parent)
        x_b = 0
    elif x_reason in FAILED_ENDS and c_reason == 'c-wall':
        x_b = last  # section 7.4: a failed (or lead-stopped) chain's last valid checkpoint
        under.append(f'X ended by {x_reason}: its endpoint is its last valid boundary')
    else:  # section 2.2, C failing early included: the first valid boundary at or past R_i
        hit = retention.first_at_or_past(x_valid, r)
        x_b = hit['boundary'] if hit else last
        if hit is None:
            under.append(f'X short of R_i ({x_reason})')
    st.update(r_usec=r, endpoints={c['name']: c_b, x['name']: x_b},
              label='under-budget' if under else 'matched', under_budget=under)
    sels = {}
    for info, b in ((c, c_b), (x, x_b)):
        sel = select_endpoint(plan, plan_path, info, b, budget)
        if not isinstance(sel, dict):
            st['waiting'] = sel
            return st
        sels[info['name']] = sel
    st.pop('waiting', None)
    root = Path(plan['root'])
    for info in (c, x):
        st.setdefault('pruned', {})[info['name']] = prune_chain(root, info, sels[info['name']], looks.get(info['name']),
                                                            counter)
    st['selected'] = {n: {k: v for k, v in s.items() if k != 'spec'} for n, s in sels.items()}
    st['done'] = True
    log(root, event='pair-done', c=c['name'], x=x['name'], label=st['label'], endpoints=st['endpoints'])
    return st


def writing(root, name):
    """A measured chain may still write: it has not ended, or its END is written but its instance is open."""
    return read_end(root, name) is None or live(root, name)


def guard_reservation(plan, root):
    """Bytes the verdict reserves: per measured chain that has not ended, the segment possibly in flight at the
    census plus the GUARD_SEGMENTS its ceiling admits; per box, a filler's whole hot set (two F segments: a filler
    keeps at most its live segment and its source, and does not wait on the guard, which would break occupancy)."""
    def segment(arm):
        return plan['arms'][arm]['segment_updates'] * plan['arms'][arm]['bytes_per_update']
    measured = sum(segment(c['arm']) for n, c in plan['chains'].items() if c['arm'] in MEASURED and writing(root, n))
    boxes = len({c['slot'] for c in plan['chains'].values()})
    replays = 0  # a replay writes until its receipt
    for n, c in plan['chains'].items():
        if c['arm'] in MEASURED:
            for rdir in (chain_dir(root, n) / 'replay').glob('b*'):
                if (rdir / 'spec.json').exists() and not (rdir / 'RECEIPT.json').exists():
                    updates = read(rdir / 'spec.json')['replay']['updates']
                    replays += updates * plan['arms'][c['arm']]['bytes_per_update']
    staging = 0  # the replay sample's frames of the selected updates it may stage (exact: hash-selected): through
    for n, c in plan['chains'].items():  # what this verdict may admit, or an ended chain's last update
        if replay_sample.sampled(plan['stage'], c['arm']):
            if writing(root, n):
                last = (admitted(chain_dir(root, n)) + GUARD_SEGMENTS) * plan['arms'][c['arm']]['segment_updates'] - 1
            else:
                last = latest(read(c['manifest']))[0] - 1
            staging += replay_sample.reservation(root, c['arm'], n, c['seed_root'], last,
                                                 plan['arms'][c['arm']]['bytes_per_update'])
    return (GUARD_SEGMENTS + 1) * measured + 2 * boxes * segment('F') + replays + staging


def sample_cycle(plan, root, infos):
    """The replay sample (tools/w5/replay_sample.py): every selected update of a sampled chain is staged before
    rolling retention runs. A chain whose staging fails keeps its unstaged selected files
    (`replay_sample.protected`)."""
    out = {}
    for n, c in sorted(plan['chains'].items()):
        info = infos.get(n)
        if info is None or not replay_sample.sampled(plan['stage'], c['arm']):
            continue
        try:
            out[n] = replay_sample.stage(root, c['arm'], n, c['seed_root'], info['chain'], info['records'])
        except (replay_sample.SampleError, OSError, ValueError) as exc:
            out[n] = {'error': str(exc)}
            log(root, chain=n, event='replay-sample-error', reason=str(exc))
    return out


def supervised(root, name):
    """A w5box supervisor holds the chain's lock (POSIX: a lock taken here would succeed only without one)."""
    path = Path(root) / 'state' / name / 'supervisor.lock'
    if os.name == 'nt' or not path.exists():
        return os.name == 'nt'
    import fcntl
    with open(path, 'a') as f:
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            return True
        fcntl.flock(f, fcntl.LOCK_UN)
        return False


def oom_closed(root, name):
    """w5box closed an instance of the chain after an OOM kill (`chain_failure`), by its supervisor or a recovery."""
    path = ledger_path(root, name)
    return path.exists() and any(r['event'] == 'close' and r.get('chain_failure') for r in w5box.Ledger(path).records())


def end_oom_failures(plan, root):
    """Section 2.1: an OOM kill is a chain failure; its last valid checkpoint is its endpoint (END, once)."""
    ended = []
    for n, c in sorted(plan['chains'].items()):
        if c['arm'] in MEASURED and read_end(root, n) is None and oom_closed(root, n):
            cdir = chain_dir(root, n)
            man = read(cdir / 'chain.json')
            boundary, receipt = latest(man, persisted=True)
            verify_unlogged_scratch_boundary(cdir, man, boundary)
            if write_once(cdir / 'END.json',
                          end_doc(n, c['arm'], 'chain-failure', boundary, receipt, 'supervise', cause='oom kill')):
                log(root, chain=n, event='end', reason='chain-failure', cause='oom kill', boundary=boundary)
                ended.append(n)
            if not live(root, n):  # the OOM-closed box has no driver left: drop its unpersisted scratch
                release_scratch(plan, n, man)
    return ended


def recover_unsupervised(plan, root):
    """A measured chain whose ledger is open while no supervisor holds it (its supervisor died) is closed by
    `w5box.py recover`: a still running instance is stopped (nothing reads its requests), its box is held, and the
    instance closes exactly from its cgroup. An unended chain is then restarted by the operator (`run`)."""
    done = []
    for n, c in sorted(plan['chains'].items()):
        if c['arm'] in MEASURED and live(root, n) and not supervised(root, n):
            code = subprocess.call([sys.executable, str(HERE / 'w5box.py'), 'recover', '--plan', w5box_plan(plan, n),
                                    '--chain', n])
            log(root, chain=n, event='recover-unsupervised', exit=code)
            done.append(n)
    return done


def enforce_ends(plan, root):
    """An ended measured chain must not keep running: a kill that did not land (a supervise crash between END and
    the request, or a lost request) is requested again once the END is older than END_KILL_GRACE."""
    kills = []
    for n, c in sorted(plan['chains'].items()):
        end = read_end(root, n) if c['arm'] in MEASURED else None
        control = Path(root) / 'state' / n / 'control'
        if end is not None and live(root, n) and time.time() - end['unix'] > END_KILL_GRACE and \
                not (control / 'kill.request').exists():
            request(plan, n, 'kill')
            kills.append(n)
    return kills


def closed_unix(root, name):
    path = ledger_path(root, name)
    closes = [r['unix'] for r in w5box.Ledger(path).records() if r['event'] == 'close'] if path.exists() else []
    return closes[-1] if closes else None


def fill_stop(plan):
    """The stage's fill stop file: every fill of the plan names it; fills of another stage do not count here."""
    return Path(plan['root']) / 'plan' / plan['label'] / 'fills' / 'STOP'


def fill_ready(root, slot, stop):
    """A filler box holds a verified filler of this stage: its `w5box.py fill` (naming this stage's stop file, which
    is not written) runs and the box has no open outage (the fill opens one before it takes the box and closes it
    only on verification)."""
    if stop.exists() or not fill_running(root, slot, stop):
        return False
    records, torn = w5box.NodeLog(Path(root) / 'state').read()
    return slot not in w5box.NodeLog.state(records, torn)['open_outages']


def fill_running(root, slot, stop=None):
    """`w5box.py fill` holds the box (its mark names a live process, and with `stop`, this stage's stop file)."""
    mark = Path(root) / 'state' / f'box{slot}.fill.json'
    if not mark.exists() or (stop is not None and read(mark).get('stop') != str(stop)):
        return False
    if os.name == 'nt':
        return True
    try:
        os.kill(read(mark)['pid'], 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def launch(a):
    """Opens a launch outage in w5box's node log on every box of the plan that has no live chain, so the stage's
    first chains start frozen (w5box holds a chain while another box's outage is open) and the node thaws once each
    box is occupied: a chain's start restores its own box, a verified filler a filler box."""
    plan = load_plan(a.plan)
    root = Path(plan['root'])
    carried_plan_ok(plan)  # carried chains: their trees before the witness, node lock or launch log
    settle_vector_tanh(plan['trainer'], root)
    carried_plan_ok(plan)  # and again after the witness, before the node lock
    node = w5box.NodeLog(root / 'state')
    opened = []
    with node.locked():
        records, torn = node.read()
        open_now = w5box.NodeLog.state(records, torn)['open_outages']
        for slot in sorted({c['slot'] for c in plan['chains'].values()}):
            owner = root / 'state' / f'box{slot}.owner.json'
            if slot in open_now or (owner.exists() and live(root, read(owner)['chain'])) or \
                    fill_running(root, slot, fill_stop(plan)):
                continue
            node.append({'event': 'outage-start', 'id': f'launch/{plan["label"]}/{slot}/{time.time_ns()}',
                         'box_slot': slot, 'chain': None, 'launch': True, 'plan': plan['label'],
                         'source': 'w5-chains', 'reason': 'stage launch: the box waits for its chain or filler',
                         'affected': w5box.node_chains(root / 'state')})
            opened.append(slot)
    w5box.enforce_node(read(fill_plan(plan)), node, 'launch')
    write(root / 'plan' / plan['label'] / 'LAUNCHED.json', {'unix': time.time(), 'opened': opened})
    log(root, event='launch', plan=plan['label'], opened=opened)
    print(json.dumps({'launched': plan['label'], 'outages_opened': opened}))
    return 0


def close_handoffs(plan, root):
    """At the stage's end: the handoff outages w5box opened for this plan's boxes as their chains closed (no
    measured chain remains to hold) are closed, so the next stage starts clear."""
    node = w5box.NodeLog(Path(root) / 'state')
    if not node.path.exists():
        return []
    slots = {c['slot'] for c in plan['chains'].values()}
    closed = []
    with node.locked():
        records, torn = node.read()
        for slot, outage in sorted(w5box.NodeLog.state(records, torn)['open_outages'].items()):
            if slot in slots and ((outage.get('handoff') and outage.get('chain') in plan['chains'])
                                  or (outage.get('launch') and outage.get('plan') == plan['label'])):
                node.append({'event': 'restored', 'outage_id': outage['id'], 'box_slot': slot,
                             'chain': outage['chain'], 'how': 'stage-ended', 'source': 'w5-chains'})
                closed.append(slot)
    if closed:
        w5box.enforce_node(read(fill_plan(plan)), node, 'stage-ended')
    return closed


def release_ended_boxes(plan, root):
    """Independent plans: an outage w5box opened for a chain that has since ended (END written, no live instance;
    with handoff off only an OOM kill opens one) is closed, so the node's other chains thaw. No filler is started."""
    node = w5box.NodeLog(Path(root) / 'state')
    if not node.path.exists():
        return []
    closed = []
    with node.locked():
        records, torn = node.read()
        for slot, outage in sorted(w5box.NodeLog.state(records, torn)['open_outages'].items()):
            n = outage.get('chain')
            if outage.get('handoff') and n in plan['chains'] and read_end(root, n) is not None and not live(root, n):
                node.append({'event': 'restored', 'outage_id': outage['id'], 'box_slot': slot, 'chain': n,
                             'how': 'chain-ended-independent', 'source': 'w5-chains'})
                closed.append(slot)
    if closed:
        w5box.enforce_node(read(fill_plan(plan)), node, 'chain-ended-independent')
    return closed


def fill_plan(plan):
    """A measured arm's w5box plan (every plan of a stage carries the same filler and roots)."""
    return next(spec['w5box_plan']['path'] for a, spec in sorted(plan['arms'].items())
                if a in MEASURED and spec['w5box_plan'])


def occupancy(plan, root):
    """Section 2.1 and amendment A1: a filler box (an F chain's slot, Stage 1b) and a box whose measured chain has
    ended (END, instance closed) hold the frozen filler while the stage runs. `w5box.py fill` (started detached
    here, filler boxes first, so measured chains start next to running fillers) runs it under the paused-box
    filler's rules: the box is an outage in the node log, so the node's measured chains stay frozen, until a
    verified filler runs; exits are replaced and repeated failures fault the box (at once escalated in Stage 1b).
    Once every measured chain has ended and closed, the plan's fill STOP file is written."""
    measured = [n for n, c in plan['chains'].items() if c['arm'] in MEASURED]
    closed = {n: read_end(root, n) is not None and not live(root, n) for n in measured}
    out = {'started': [], 'stopped': []}
    stop = fill_stop(plan)  # the plan's fills end with its stage; a fill started late sees it and exits at once
    marks = stop.parent
    if measured and all(closed.values()):
        if not stop.exists():
            marks.mkdir(parents=True, exist_ok=True)
            stop.write_text('')
            out['stopped'] = sorted(c['slot'] for c in plan['chains'].values() if fill_running(root, c['slot'], stop))
        out['handoffs_closed'] = close_handoffs(plan, root)
        return out
    verdict = read(Path(root) / 'GUARD.json') if (Path(root) / 'GUARD.json').exists() else {}
    if not verdict.get('ok') or verdict.get('plan') != plan['label'] or \
            time.time() - verdict.get('unix', 0) > GUARD_MAX_AGE:
        out['held'] = 'no fresh ok guard verdict of this plan: no filler starts (an empty box stays an outage)'
        return out
    boxes = [(c['slot'], n, None) for n, c in sorted(plan['chains'].items()) if c['arm'] == 'F']
    boxes += [(plan['chains'][n]['slot'], n, closed_unix(root, n)) for n in sorted(measured) if closed[n]]
    for slot, n, since in boxes:
        mark = marks / f'box{slot}.json'
        if fill_running(root, slot, stop) or \
                (mark.exists() and time.time() - read(mark)['unix'] < FILL_START_GRACE):
            continue
        cmd = [sys.executable, str(HERE / 'w5box.py'), 'fill', '--plan', fill_plan(plan), '--slot', str(slot),
               '--stop', str(stop)]
        if since is not None:
            cmd += ['--empty-since', repr(since)]
        kwargs = {'creationflags': subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == 'nt' else \
            {'start_new_session': True}
        marks.mkdir(parents=True, exist_ok=True)
        with open(marks / f'box{slot}.log', 'ab') as log_file:
            subprocess.Popen(cmd, stdout=log_file, stderr=log_file, stdin=subprocess.DEVNULL, **kwargs)
        write(mark, {'unix': time.time(), 'for': n})
        log(root, event='fill-start', slot=slot, box_of=n, empty_since=since)
        out['started'].append(slot)
    return out


def inside_segment(path, root):
    """The path, resolved through links, lies in a chain segment directory of the root (`chains/<chain>/seg-<n>`)."""
    real, chains_dir = Path(os.path.realpath(path)), Path(os.path.realpath(Path(root) / 'chains'))
    return any(q.parent.parent == chains_dir and retention.SEGMENT_DIR.fullmatch(q.name) for q in [real, *real.parents])


def counter_safe(plan, root):
    """The ByteCounter's precondition for the plan's own output locations: none of them resolves into a chain segment
    (hold, retention logs, the replay sample's staging, fillers, replays, snapshot directories, LOG and guard files)."""
    root = Path(root)
    places = [root / n for n in ('hold', 'retention', 'replay-sample', 'fillers', 'state', 'plan', 'pairs', 'LOG.jsonl',
                                 'GUARD.json', 'GUARD-SPENT.json')]
    for c in plan['chains'].values():
        if c['manifest']:
            places.append(retention.snapshot_dir(c['manifest'], read(c['manifest'])))
            places.append(Path(c['manifest']).parent / 'replay')
    return not any(inside_segment(p, root) for p in places)


def cycle(plan, plan_path, now=None, caches=None, fills=True, counter=None, guard_only=False):
    """One supervise cycle. `caches` (manifest path to `retention.IndexCache`, kept by `supervise --loop` across
    cycles) gives the same decisions without reading every index record and file again; `fills=False` (the box
    throughput command) starts no fillers. `counter` (a `retention.ByteCounter`, kept across cycles too) gives the
    guard's used bytes without walking finished segments again; every deletion here is reported to it.

    `guard_only` (`supervise --guard-only`, a recovery mode for independent plans without pairs) keeps the chains
    admitted: it refreshes every index (appending rows), records looks, and publishes GUARD.json and SUPERVISE.json.
    It still runs the cycle's safety steps, which can act on processes and files: `w5box.py recover` for a chain
    whose w5box supervisor died (it stops a running instance), OOM ends (END.json, and for a box with no driver
    left the unmount and removal of its unpersisted scratch segment), kill requests for ended chains, and the
    release of ended chains' boxes. It makes no pair decision, snapshot or selection, stages no replay sample, runs
    no rolling retention and purges no hold folder, and starts no filler. Without retention the used bytes only
    grow, so the guard refuses admission once the cap is reached."""
    if guard_only:
        guard_only_allowed(plan)  # every cycle: a reloaded plan or a direct call is checked too
    now = time.time() if now is None else now
    root = Path(plan['root'])
    names = {n for n, c in plan['chains'].items() if c['arm'] in MEASURED}
    names |= {p['C'] for p in plan['pairs'].values()}
    for n in sorted(names):  # carried chains: their trees are real and theirs before recovery, reads or writes
        carried_chain_dir_ok(plan, root, n)
        require(not (chain_dir(root, n) / REPIN_PENDING).exists(),
                f'{n}: a trainer re-pin is pending (supervise resumes after repin end or abort)')
    recovered = recover_unsupervised(plan, root)  # before anything reads the chains: dead supervisors' instances
    oom_failures = end_oom_failures(plan, root)  # close, and OOM closes become chain failures, first
    infos = {n: chain_info(root, n, caches) for n in sorted(names)}
    looks = {n: look(i, plan['r_nom_usec']) for n, i in infos.items()}
    report = {'unix': now, 'pairs': {}, 'retention': {}, 'recovered': recovered, 'oom_failures': oom_failures}
    budget = load_budget(root)
    pairs = {} if guard_only else plan['pairs']
    for key, pair in sorted(pairs.items()):
        c, x = infos[pair['C']], infos[pair['X']]
        pdir = root / 'pairs' / f'{pair["C"]}--{pair["X"]}'
        st = read(pdir / 'PAIR.json') if (pdir / 'PAIR.json').exists() else {
            'schema': PAIR_SCHEMA, 'c': pair['C'], 'x': pair['X'], 'pair': int(key)}
        if not st.get('done'):
            try:
                if x['end'] is None and (x['records'] or x['live']):
                    st['last_decision'] = pair_decide(plan, c, x, st, now, budget)
                    x['end'] = read_end(root, x['name'])
                if c['end'] is not None and x['end'] is not None and not c['live'] and not x['live']:
                    x = infos[pair['X']] = chain_info(root, pair['X'], caches)
                    if pair.get('c_external'):
                        external_partner_ok(pair, c['chain'])  # before its selection, replay or prune
                    st = pair_finalize(plan, plan_path, c, x, st, looks, budget, counter)
                st.pop('blocked', None)
            except (Stop, SystemExit) as exc:
                st['blocked'] = str(exc)
            write(pdir / 'PAIR.json', st)
        report['pairs'][key] = {k: st.get(k) for k in ('label', 'r_usec', 'endpoints', 'done', 'waiting', 'blocked')}
        report['pairs'][key]['action'] = (st.get('last_decision') or {}).get('action')
    for key, pair in sorted(pairs.items()):  # snapshots, once every pair's requests are out
        pdir = root / 'pairs' / f'{pair["C"]}--{pair["X"]}'
        st = read(pdir / 'PAIR.json') if (pdir / 'PAIR.json').exists() else {}
        if st.get('done') or not st.get('snapshotting') or not st.get('snapshot_size'):
            continue
        try:
            report['pairs'][key]['snapshots_made'] = cut_snapshots(
                plan, infos[pair['X']], st, st['snapshot_size'], budget, index_cache(caches, infos[pair['X']]['path']))
            st.pop('snapshot_error', None)
        except (Stop, SystemExit) as exc:
            st['snapshot_error'] = str(exc)
        write(pdir / 'PAIR.json', st)
    pair_state = {}
    for pair in plan['pairs'].values():
        pdir = root / 'pairs' / f'{pair["C"]}--{pair["X"]}'
        if (pdir / 'PAIR.json').exists():
            pair_state[pair['X']] = read(pdir / 'PAIR.json')
    # The admission census is read before the prune: whatever any verdict admits after it (one run in flight and
    # GUARD_SEGMENTS more) is inside the next verdict's reservation and the per-chain hot cap.
    ceilings = {n: admitted(chain_dir(root, n)) + GUARD_SEGMENTS for n, c in plan['chains'].items()
                if c['arm'] in MEASURED and writing(root, n)}
    report['replay_sample'] = None if guard_only else sample_cycle(plan, root, infos)
    for n in sorted(n for n in names if n in plan['chains'] and not guard_only):
        info = infos[n]
        if info['end'] is not None or read_end(root, n) is not None or not info['records']:
            continue
        st = pair_state.get(n, {})
        snap_from = st.get('snapshot_from') if st.get('snapshotting') else None
        doc = retention.plan(info['path'], snap_from, index_cache(caches, info['path']))
        # The look is found again on an index at least as new as the plan's, so a look boundary the plan already
        # saw is recorded and kept before anything is deleted.
        fresh_chain, fresh = chain_index(info['path'], caches)
        info = dict(info, chain=fresh_chain, records=fresh)
        looks[n] = look(info, plan['r_nom_usec'])
        owed = repin_unconfirmed(fresh_chain)  # the first segment on a new trainer awaits its confirmation: the
        # state it started from stays (the re-pin back proves gate (a) on that segment, from that state)
        keep = protected_paths(info, ({looks[n]['boundary']} if looks.get(n) else set())
                               | ({owed['boundary']} if owed else set()))
        doc['checkpoints'] = [i for i in doc['checkpoints'] if i['path'] not in keep]
        c = plan['chains'][n]
        if replay_sample.sampled(plan['stage'], c['arm']):  # selected updates not yet staged keep their files
            sample = replay_sample.protected(root, c['arm'], n, c['seed_root'], info['chain'], fresh)
            doc['trajectories'] = [i for i in doc['trajectories'] if i['path'] not in sample]
        (root / 'retention').mkdir(parents=True, exist_ok=True)
        if guarded(info.get('chain') or {}):  # a guarded chain deletes only its own files
            own = Path(info['path']).parent.resolve()
            stray = [i['path'] for i in doc['checkpoints'] + doc['trajectories']
                     if own not in Path(i['path']).resolve().parents]
            require(not stray, f'{n}: retention would delete files outside its chain directory: {stray[:3]}')
        removed = retention.apply(doc, root / 'retention' / f'{n}.jsonl')
        if counter is not None:
            counter.invalidate([i['path'] for i in doc['checkpoints'] + doc['trajectories']])
        report['retention'][n] = {'removed': removed, 'bytes': sum(i['bytes'] for i in doc['checkpoints'])
                                  + sum(i['bytes'] for i in doc['trajectories'])}
    report['kills'] = enforce_ends(plan, root)
    if plan.get('independent'):
        report['fills'] = None
        report['released_boxes'] = release_ended_boxes(plan, root)
    else:
        report['fills'] = occupancy(plan, root) if fills and not guard_only else None
    report['purged'] = None if guard_only else purge_hold(root, plan['hold_days'], now)
    if guard_only:
        report['guard_only'] = True
    next_bytes = guard_reservation(plan, root)
    manifests = [c['manifest'] for c in plan['chains'].values() if c['manifest']]
    safe = counter is not None and counter_safe(plan, root)
    g = retention.guard([root], plan['byte_cap'], next_bytes, manifests,
                        None if caches is None else {Path(m).as_posix(): index_cache(caches, m) for m in manifests},
                        counter if safe else None)
    write(root / 'GUARD.json', dict(g, unix=time.time(), plan=plan['label'], ceilings=ceilings, id=time.time_ns(),
                                    headroom=g['cap_bytes'] - g['used_bytes'] - g['next_bytes']))
    report['guard'] = {k: g[k] for k in ('ok', 'used_bytes', 'next_bytes', 'cap_bytes')}
    if counter is not None and not safe:
        report['guard']['counter'] = 'off: an output location resolves into a chain segment (walked everything)'
    if counter is not None and counter.mismatches:  # a finished segment changed outside the supervisor
        report['guard']['recount_mismatches'] = counter.mismatches[-20:]
    write(root / 'plan' / plan['label'] / 'SUPERVISE.json', report)
    return report


def guard_only_allowed(plan):
    """`supervise --guard-only` runs only for an independent plan without pairs and without filler chains: it makes
    no pair decision or resume and starts no filler, which such a plan would wait on. `cycle` checks it on every
    guard-only cycle (a reloaded plan included)."""
    require(not plan['pairs'], '--guard-only refuses a plan with pairs (it makes no pair decision or resume)')
    require(plan.get('independent') is True, '--guard-only refuses a plan that is not independent (fillers)')
    fillers = sorted(n for n, c in plan['chains'].items() if c['arm'] == 'F')
    require(not fillers, f'--guard-only refuses a plan with filler chains {fillers} (it starts no filler)')


def supervise(a):
    plan = load_plan(a.plan)
    if getattr(a, 'guard_only', False):
        guard_only_allowed(plan)
    root = Path(plan['root'])
    carried_plan_ok(plan)  # carried chains: their trees before the supervise lock
    held = lock(root / 'SUPERVISE.lock')
    require(held is not None, 'another supervise holds this node')
    try:
        caches = {}  # each chain's index records and settled state, kept across cycles
        counter = retention.ByteCounter()  # finished segments' byte totals, kept across cycles
        while True:
            report = cycle(plan, Path(a.plan).resolve(), caches=caches, counter=counter,
                           guard_only=getattr(a, 'guard_only', False))
            print(json.dumps(report, sort_keys=True), flush=True)
            if not a.loop:
                return 0
            if FAST_GUARD_WAITS:
                supervise_wait(plan, root, a.loop)
            else:
                time.sleep(a.loop)
            plan = load_plan(a.plan)
    finally:
        unlock(held)


def ceiling_near(root, ceilings):
    """A chain of the verdict's ceilings that may still start segments (no END, no STOP) is at its ceiling or one
    admission from it, so its driver soon waits for the next verdict; None if no chain is."""
    for n, ceiling in sorted(ceilings.items()):
        cdir = chain_dir(root, n)
        if (cdir / 'END.json').exists() or stopped(root, cdir):
            continue
        try:
            count = admitted(cdir)
        except (OSError, ValueError):  # only decides an early wake: look again at the next poll
            continue
        if count >= ceiling - 1:
            return n
    return None


def supervise_wait(plan, root, loop):
    """FAST_GUARD_WAITS: the sleep between two `supervise --loop` cycles, at most `loop` seconds and at least
    SUPERVISE_FLOOR (when `loop` allows), ended early once `ceiling_near` names a chain of the plan's fresh ok verdict
    just written. Every cycle sets each ceiling to the chain's count plus GUARD_SEGMENTS, so a wake needs
    GUARD_SEGMENTS - 1 admissions since the census; a refused verdict, or one that is or becomes stale, is slept out.
    Returns the chain that woke it, or None."""
    start = time.monotonic()
    try:
        verdict = read(Path(root) / 'GUARD.json')
    except (OSError, ValueError):
        verdict = {}
    ours = verdict.get('ok') and verdict.get('plan') == plan['label']
    ceilings = (verdict.get('ceilings') or {}) if ours else {}
    fresh_until = verdict.get('unix', 0) + GUARD_MAX_AGE
    time.sleep(min(loop, SUPERVISE_FLOOR))
    while True:
        left = loop - (time.monotonic() - start)
        if left <= 0:
            return None
        if time.time() > fresh_until:  # stale from here on: no early wake
            ceilings = {}
        near = ceiling_near(root, ceilings)
        if near is not None:
            return near
        time.sleep(min(SUPERVISE_WAKE_POLL, left))


# ---------------------------------------------------------------- status, segcheck, fillers

def status(a):
    plan = load_plan(a.plan, check=False)
    root = Path(plan['root'])
    out = {'plan': plan['label'], 'stage': plan['stage'], 'chains': {}, 'pairs': {}}
    for name, c in sorted(plan['chains'].items()):
        row = {'arm': c['arm'], 'slot': c['slot'], 'pair': c['pair'], 'seed_root': c['seed_root'],
               'live': live(root, name), 'paused': (root / 'state' / name / 'paused.json').exists()}
        if c['manifest']:
            man = read(c['manifest'])
            boundary, receipt = latest(man)
            end = read_end(root, name)
            row.update(segments=len(man['segments']), boundary=boundary, launched_unix=man['launched_unix'],
                       ledger_usec=((receipt or {}).get('chain_ledger') or {}).get('usec'),
                       end=None if end is None else end['reason'],
                       failure=(chain_dir(root, name) / 'FAILURE.json').exists(),
                       look=(chain_dir(root, name) / 'LOOK.json').exists(),
                       selected=(chain_dir(root, name) / 'SELECTED.json').exists())
        out['chains'][name] = row
    for key, pair in sorted(plan['pairs'].items()):
        path = root / 'pairs' / f'{pair["C"]}--{pair["X"]}' / 'PAIR.json'
        st = read(path) if path.exists() else {}
        out['pairs'][key] = {k: st.get(k) for k in ('label', 'r_usec', 'endpoints', 'done', 'waiting', 'blocked')}
        out['pairs'][key]['action'] = (st.get('last_decision') or {}).get('action')
    if (root / 'GUARD.json').exists():
        g = read(root / 'GUARD.json')
        out['guard'] = {'ok': g['ok'], 'used_bytes': g['used_bytes'], 'cap_bytes': g['cap_bytes'],
                        'age_seconds': round(time.time() - g['unix'])}
    print(json.dumps(out, indent=1))
    return 0


def segcheck(a):
    """On this host: two updates of the arm's recipe as one native run and as two one-update segments; equal after
    states and trajectories (path and timing fields aside) are the regeneration receipt for segmenting."""
    plan = load_plan(a.plan)
    require(not any(guarded_entry(c) for c in plan['chains'].values()),
            'segcheck does not run on a carried plan (use an ordinary plan of the same recipe)')
    arm = load_arm(plan['arms'][a.arm]['file']['path'])
    out = Path(plan['root']) / 'segcheck' / f'{a.arm}-{time.strftime("%Y%m%dT%H%M%S")}'
    seed = 'w5/segcheck'

    def go(cfg, label):
        path = out / f'{label}.json'
        write(path, cfg)
        return run_trainer(arm, path, None, out / f'{label}-logs')[0]

    codes = [go(arm_config(arm, seed, 0, 2, out / 'whole'), 'whole'),
             go(arm_config(arm, seed, 0, 1, out / 'seg-a'), 'seg-a')]
    codes.append(go(arm_config(arm, seed, 1, 1, out / 'seg-b', next_source(out / 'seg-a'),
                               carry=next_carry(out / 'seg-a')), 'seg-b'))
    whole = list(qual.iterations(out / 'whole'))
    split = list(qual.iterations(out / 'seg-a')) + list(qual.iterations(out / 'seg-b'))
    states = ([u['after_state_sha256'] for _, u, _ in whole], [u['after_state_sha256'] for _, u, _ in split])
    trajectories = len(whole) == len(split) and all(
        [qual.strip(qual.read(p['path']), qual.PATH_KEYS) for p in x['trajectories']] ==
        [qual.strip(qual.read(p['path']), qual.PATH_KEYS) for p in y['trajectories']]
        for (_, _, x), (_, _, y) in zip(whole, split))
    record = {'schema': SEGCHECK_SCHEMA, 'arm': a.arm, 'arm_file': plan['arms'][a.arm]['file'],
              'trainer_sha256': arm['trainer']['sha256'], 'host_class': plan['host_class'], 'exits': codes,
              'states_whole': states[0], 'states_segmented': states[1],
              'trajectories_equal_apart_from_paths': trajectories,
              'pass': not any(codes) and len(whole) == 2 and states[0] == states[1] and trajectories}
    write(a.out, record)
    print(json.dumps(record, indent=1))
    return 0 if record['pass'] else 1


def clean_fillers(a):
    """A stage's end: every filler tree (`<root>/fillers/slot<k>`) whose filler is not running."""
    plan = load_plan(a.plan, check=False)
    carried_plan_ok(plan)
    root = Path(plan['root'])
    trees = []
    paused = {c['slot'] for n, c in plan['chains'].items() if (root / 'state' / n / 'paused.json').exists()}
    for slot_dir in sorted((root / 'fillers').glob('slot*')):
        slot = int(slot_dir.name[4:])
        if slot not in paused and not fill_running(root, slot):
            trees.append(slot_dir)
    size = sum(retention.tree_bytes(t) for t in trees)
    if a.apply:
        for t in trees:
            require(not is_link(t), f'{t} is a link')
            shutil.rmtree(t)
        log(root, event='clean-fillers', trees=[t.as_posix() for t in trees], bytes=size)
    print(json.dumps({'trees': [t.as_posix() for t in trees], 'bytes': size, 'deleted': a.apply}, indent=1))
    return 0


# ---------------------------------------------------------------- box throughput (Stage 0)

THROUGHPUT_SEED_ROOT = 'w5/throughput'
THROUGHPUT_QUALIFICATION = 'w5-box-throughput'
THROUGHPUT_POLL = 0.5
THROUGHPUT_CYCLE = 10.0
THROUGHPUT_STOP_GRACE = 600.0
DURABLE_SCHEMA = 'w5-durable-window/v1'
STAGE0_EXIT_SCHEMA = 'w5-stage0-exit/v1'
X_CAP_DAYS = retention.X_CAP_SECONDS / retention.DAY  # 10.5: section 6's launch bound and default cap
RESPONSE_CAP_DAYS = 14.0  # section 6: the cap response applies up to 14 projected days
RESPONSE_CAP_FACTOR = 1.2


def arm_binding(plan, arm):
    """w5box's throughput binding of the arm's launch plan (arm-level: any of its chains gives the same)."""
    spec = (plan['arms'].get(arm) or {}).get('w5box_plan')
    require(spec is not None, f'the plan has no w5box launch plan for arm {arm}')
    box = read(spec['path'])
    require(box['chains'], f'the {arm} launch plan has no chains')
    return w5box.throughput_binding(box, next(iter(box['chains'].values())))


def plan_slots(plan):
    """The box slots a plan's chains may use: its `box_slots`, else every slot of the layout."""
    return plan.get('box_slots') or list(range(len(read(plan['layout']['path'])['boxes'])))


def throughput_inputs(plan, arm, label, count, seed_root):
    """A phase's Stage 0 inputs: the plan's own inputs (so arm file, filler and launch specification are the same
    bytes) with `count` chains of `arm` on the plan's first `count` slots (slots 0 to count - 1 unless the plan names
    `box_slots`), all on one seed root, and no throughput records (a stale one would make w5box check it)."""
    check_pin(plan['inputs'], 'the plan inputs')
    slots = plan_slots(plan)
    require(1 <= count <= len(slots), f'a phase of {count} boxes on a plan of {len(slots)}')
    doc = copy.deepcopy(read(plan['inputs']['path']))
    doc['stage'], doc['label'] = '0', f'{label}-{arm.lower()}-p{count}'
    require(NAME.fullmatch(f'{doc["label"]}-s{count - 1}') is not None,
            f'label {label}: phase and chain names must be lowercase letters, digits and dashes (32 at most)')
    for spec in doc['arms'].values():
        spec.pop('throughput', None)
    doc['chains'] = {f'{doc["label"]}-s{k}': {'arm': arm, 'slot': k, 'seed_root': seed_root} for k in slots[:count]}
    return doc


def throughput_plans(plan_path, arm, label, counts, seed_root=THROUGHPUT_SEED_ROOT):
    """The phase plans, each checked to bind exactly what the plan launches for the arm, with fresh chains."""
    plan = load_plan(plan_path)
    require(arm in MEASURED, f'{arm} is not a measured arm')
    binding = arm_binding(plan, arm)
    full = len(binding['box_slots']) if 'box_slots' in binding else binding['boxes']
    require(counts and counts[0] == 1 and counts[-1] == full and counts == sorted(set(counts)),
            f'phase box counts must rise from 1 to every box ({full}): {counts}')
    root = Path(plan['root'])
    out = []
    for count in counts:
        doc = throughput_inputs(plan, arm, label, count, seed_root)
        for name in doc['chains']:
            require(not chain_dir(root, name).exists(), f'{name} exists: a throughput label is used once')
        inputs_path = root / 'plan' / doc['label'] / 'INPUTS.json'
        write(inputs_path, doc)
        path, phase = make_plan(inputs_path)
        require(arm_binding(phase, arm) == binding, f'phase {doc["label"]} binds another launch specification')
        out.append((path, phase))
    return plan, binding, out


def node_idle(root):
    """No chain, fill or open outage, fault or freeze on the node: the phases measure the boxes alone."""
    state = Path(root) / 'state'
    owners = [p.name for p in state.glob('box*.owner.json')]
    fills = [p.name for p in state.glob('box*.fill.json')]
    records, torn = w5box.NodeLog(state).read()
    node = w5box.NodeLog.state(records, torn)
    require(not owners and not fills, f'the node runs chains or fills: {owners + fills}')
    require(not node['frozen'], 'the node log has an open outage, fault, freeze or torn tail')


def meminfo():
    try:
        rows = dict(line.split(':', 1) for line in Path('/proc/meminfo').read_text().splitlines() if ':' in line)
    except OSError:
        return {}
    return {k: int(rows[k].split()[0]) * 1024 for k in ('MemAvailable', 'Committed_AS') if k in rows}


def sample_memory(plan, peaks, node):
    """Each running chain cgroup's `memory.peak` (else `memory.current`), and the node's MemAvailable and
    Committed_AS, folded into the phase's extremes."""
    for name, c in plan['chains'].items():
        cg = Path(plan['cgroup_root']) / f'box{c["slot"]}' / 'chain'
        for f in ('memory.peak', 'memory.current'):
            try:
                value = int((cg / f).read_text().split()[0])
            except (OSError, ValueError, IndexError):
                continue
            peaks[name] = max(peaks.get(name) or 0, value)
            break
    info = meminfo()
    if 'MemAvailable' in info:
        node['mem_available_min_bytes'] = min(node.get('mem_available_min_bytes') or info['MemAvailable'],
                                              info['MemAvailable'])
    if 'Committed_AS' in info:
        node['committed_as_max_bytes'] = max(node.get('committed_as_max_bytes') or 0, info['Committed_AS'])


def box_threads(plan, slot):
    return len(read(plan['layout']['path'])['boxes'][slot]['cpus'])


def box_measurement(plan, name, updates, threads, memory_peak=None):
    """One box's completed work over its first `updates` updates (module docstring, "Box throughput")."""
    root = Path(plan['root'])
    c = plan['chains'][name]
    _, records = retention.index(c['manifest'])
    require(len(records) >= updates, f'{name} completed {len(records)} of {updates} updates')
    recs = records[:updates]
    require(all(r['ledger_usec'] is not None and r['unix_seconds'] is not None for r in recs),
            f'{name}: an update receipt lacks its chain ledger')
    require({r['instance'] for r in recs} == {0}, f'{name}: the window spans a launcher restart')
    led = w5box.Ledger(ledger_path(root, name)).records() if ledger_path(root, name).exists() else []
    starts = [r['unix'] for r in led if r['event'] == 'start' and r['instance'] == 0]
    require(starts, f'{name}: no launcher start in its ledger')
    start, end = starts[0], recs[-1]['unix_seconds']
    held = sum(max(0.0, min(end, b) - max(start, a)) for a, b in frozen_intervals(root, end))
    seconds, usec = end - start - held, recs[-1]['ledger_usec']
    require(seconds > 0 and usec > 0, f'{name}: no in-box wall or CPU over the window')
    cpu_per_wall = usec / 1e6 / seconds
    return {'chain': name, 'slot': c['slot'], 'updates': updates, 'seconds': seconds, 'ledger_usec': usec,
            'start_unix': start, 'end_unix': end, 'held_seconds': held,
            'updates_per_wall_second': updates / seconds, 'updates_per_cpu_second': updates / (usec / 1e6),
            'in_box_cpu_per_wall': cpu_per_wall, 'in_box_utilization': cpu_per_wall / threads,
            'memory_peak_bytes': memory_peak,
            'identity': {f'b{r["boundary"]:09d}': r['after_state_sha256'] for r in recs}}


def overlap_seconds(intervals, a, b):
    return sum(max(0.0, min(b, y) - max(a, x)) for x, y in intervals)


def durable_window(start, chains_in, holds=(), ended=None, pre_launch=None, observation=None):
    """The companion durable metric of one window (module docstring, "Durable throughput"). It is a pure function
    of recorded observations, so fixtures can drive it with a fake clock:
    - start: the common start (unix), taken before the launch hold and every spawn;
    - chains_in: chain -> {'arm', 'target' (updates), 'commits' (its commit-log rows), 'unreadable' (skipped
      lines), 'starts' ([instance, unix] of each instance start in its ledger), and optionally 'receipt_unix' (the
      native receipt time of the target boundary) and 'state' (the index's after-state hash at the target)};
    - holds: node-frozen (a, b) intervals; ended: when the window's last chain had ended (teardown follows the
      window); pre_launch: seconds spent before `start` (the phase's guard verdict); observation: clock facts.
    A chain counts exactly its target once its commits cover boundaries 1 to the target. Its durable time is the
    latest commit among the segments that hold those boundaries; committed work past the target is overshoot,
    reported and never counted. A chain short of its target, or with a commit before `start`, is a failure: the
    window is then incomplete and has no aggregate rate. A commit whose after-state differs from the index's at the
    same boundary stops."""
    per_chain, failures = {}, []
    for name in sorted(chains_in):
        c = chains_in[name]
        target = c['target']
        rows = c.get('commits') or []
        by, repeats = commit_index(rows, name)
        prefix = committed_prefix(by)
        through = prefix[-1]['boundary'] if prefix else 0
        held = []  # the committed segments that hold boundaries 1 to the target
        for p in prefix:
            held.append(p)
            if p['boundary'] >= target:
                break
        starts = sorted((u, i) for i, u in c.get('starts') or [])
        instances = sorted({i for _, i in starts} | {p['instance'] for p in by.values()
                                                       if p.get('instance') is not None})
        row = {'arm': c['arm'], 'target_updates': target, 'committed_through': through,
               'segments_committed': len(prefix), 'repeated_observations': repeats,
               'unreadable_lines': c.get('unreadable', 0), 'instances': instances,
               'restarts': max(0, len(instances) - 1), 'start_unix': starts[0][0] if starts else None,
               'launch_offset_seconds': starts[0][0] - start if starts else None, 'complete': False,
               'durable_unix': None, 'elapsed_seconds': None, 'overshoot_updates': 0, 'how': None,
               'publication_lag_seconds': None, 'housekeeping_seconds': None}
        early = sorted(p['segment'] for p in by.values() if p['unix'] < start)
        if early:
            failures.append({'chain': name, 'reason': f'segments {early} committed before the window start'})
        elif not held or held[-1]['boundary'] < target:
            failures.append({'chain': name, 'reason': f'committed through boundary {through} of {target}'})
        else:
            last = held[-1]
            unix = max(p['unix'] for p in held)
            if last['boundary'] == target and c.get('state') is not None and last.get('state') is not None:
                require(last['state'] == c['state'], f'{name}: the commit of boundary {target} names after-state '
                                                     f'{last["state"]}, the index {c["state"]}')
            keep = [r['seconds'] for r in rows if r.get('event') == 'housekeeping' and r['segment'] == last['segment']]
            row.update(complete=True, durable_unix=unix, elapsed_seconds=unix - start,
                       overshoot_updates=through - target, how=last.get('how'),
                       publication_lag_seconds=(unix - c['receipt_unix'] if c.get('receipt_unix') is not None
                                                else None),
                       housekeeping_seconds=keep[0] if keep else None)
        per_chain[name] = row
    ends = [r['durable_unix'] for r in per_chain.values() if r['complete']]
    complete = bool(per_chain) and not failures
    end = max(ends) if complete else None
    if complete and end <= start:
        failures.append({'chain': None, 'reason': 'no wall time between the start and the last commit'})
        complete, end = False, None
    elapsed = end - start if complete else None
    target_updates = sum(r['target_updates'] for r in per_chain.values())
    per_arm = {}
    for arm in sorted({r['arm'] for r in per_chain.values()}):
        rows = [r for r in per_chain.values() if r['arm'] == arm]
        done = all(r['complete'] for r in rows) and complete
        arm_end = max(r['durable_unix'] for r in rows) if done else None
        updates = sum(r['target_updates'] for r in rows)
        per_arm[arm] = {'chains': len(rows), 'target_updates': updates, 'complete': done,
                        'updates': updates if done else None, 'end_unix': arm_end,
                        'elapsed_seconds': arm_end - start if done else None,
                        'updates_per_hour': updates / (arm_end - start) * 3600 if done else None,
                        'updates_per_hour_over_window': updates / elapsed * 3600 if done else None}
    first = [r['start_unix'] for r in per_chain.values() if r['start_unix'] is not None]
    window_end = end if complete else ended
    keep = [r['housekeeping_seconds'] for r in per_chain.values() if r['housekeeping_seconds'] is not None]
    return {'schema': DURABLE_SCHEMA, 'complete': complete, 'start_unix': start, 'end_unix': end,
            'elapsed_seconds': elapsed, 'chains': len(per_chain), 'target_updates': target_updates,
            'updates': target_updates if complete else None,
            'updates_per_hour': target_updates / elapsed * 3600 if complete else None,
            'completion_skew_seconds': max(ends) - min(ends) if complete else None,
            'launch_skew_seconds': max(first) - min(first) if first else None,
            'held_seconds': overlap_seconds(holds, start, window_end) if window_end is not None else None,
            'teardown_seconds': ended - end if complete and ended is not None else None,
            'pre_launch_seconds': pre_launch,
            'final_housekeeping_seconds': sum(keep) if keep else None,
            'repeated_observations': sum(r['repeated_observations'] for r in per_chain.values()),
            'unreadable_lines': sum(r['unreadable_lines'] for r in per_chain.values()),
            'observation': observation or {}, 'failures': failures, 'per_arm': per_arm, 'per_chain': per_chain}


def phase_durable(plan, names, updates, start, boxes=None, ended=None, poll=None, pre_launch=None):
    """durable_window over a phase's recorded observations: every chain's commit log and ledger starts, the node's
    frozen intervals and, once the phase has box measurements, the native receipt time and the index's after-state
    of boundary N."""
    root = Path(plan['root'])
    measured = {b['chain']: b for b in boxes or ()}
    chains_in = {}
    for n in names:
        rows, bad = read_commits(chain_dir(root, n))
        path = ledger_path(root, n)
        led = w5box.Ledger(path).records() if path.exists() else []
        b = measured.get(n)
        chains_in[n] = {'arm': plan['chains'][n]['arm'], 'target': updates, 'commits': rows, 'unreadable': bad,
                        'starts': [[r['instance'], r['unix']] for r in led if r['event'] == 'start'],
                        'receipt_unix': b['end_unix'] if b else None,
                        'state': b['identity'].get(f'b{updates:09d}') if b else None}
    observation = {'clock': 'time.time (unix wall clock) on one host, every observer',
                   'resolution_seconds': time.get_clock_info('time').resolution, 'poll_seconds': poll,
                   'commit_log': f'chains/<name>/{COMMIT_LOG}'}
    holds = frozen_intervals(root, ended if ended is not None else time.time())
    return durable_window(start, chains_in, holds, ended, pre_launch, observation)


def phase_failure(plan, message, names, updates, start, ended, poll, pre_launch):
    """The phase's Stop, carrying its durable block as far as its chains got (the failed record keeps it)."""
    exc = Stop(message)
    try:
        exc.durable = phase_durable(plan, names, updates, start, None, ended, poll, pre_launch)
    except (Stop, OSError, KeyError, TypeError, ValueError) as why:
        exc.durable = {'schema': DURABLE_SCHEMA, 'complete': False, 'error': str(why)}
    return exc


def durable_summary(phases):
    """Each phase's durable rate beside the sum of its box rates (the guard's full-node rate for the last phase)."""
    out = []
    for p in phases:
        d = p.get('durable') or {}
        box = sum(b['updates_per_wall_second'] for b in p['boxes']) * 3600
        rate = d.get('updates_per_hour')
        out.append({'concurrent_boxes': p['concurrent_boxes'], 'complete': d.get('complete'),
                    'updates': d.get('updates'), 'elapsed_seconds': d.get('elapsed_seconds'),
                    'updates_per_hour': rate, 'box_rate_sum_updates_per_hour': box,
                    'durable_over_box_rate_sum': rate / box if rate is not None and box else None})
    return out


def throughput_record(binding, phases, meta):
    """The `w5-box-throughput/v1` record, checked by w5box's own guard rule before it is returned."""
    record = {'schema': w5box.THROUGHPUT_SCHEMA, 'binding': binding, 'phases': phases, 'qualification': meta}
    try:
        guard = w5box.require_throughput(record, binding)
    except (w5box.Refusal, KeyError, IndexError) as exc:
        raise Stop(f'the record fails the launcher guard: {exc}')
    serial = phases[0]['boxes'][0]['updates_per_wall_second']
    full = phases[-1]['boxes']
    record['summary'] = dict(guard, serial_updates_per_second=serial,
                             full_node_speedup=guard['full_node_updates_per_second'] / serial,
                             per_box_rate_vs_serial=guard['full_node_updates_per_second'] / len(full) / serial,
                             in_box_utilization=[b['in_box_utilization'] for b in full],
                             durable=durable_summary(phases))
    record['pass'] = True
    return record


def identity_differences(phases):
    ref = phases[0]['boxes'][0]['identity'] if phases and phases[0]['boxes'] else {}
    out = []
    for phase in phases:
        for b in phase['boxes']:
            diff = sorted(k for k in set(ref) | set(b['identity']) if ref.get(k) != b['identity'].get(k))
            if diff:
                out.append({'chain': b['chain'], 'first': diff[0], 'count': len(diff)})
    return out


def spawn_run(plan_path, name, max_wall):
    """The chain through `chains.py run` (and so the guarded w5box launcher) in qualification mode."""
    return subprocess.Popen([sys.executable, str(HERE / 'chains.py'), 'run', '--plan', str(plan_path), '--chain',
                             name, '--qualification', THROUGHPUT_QUALIFICATION, '--max-wall-seconds',
                             str(max_wall)], stdin=subprocess.DEVNULL)


def launch_phase(plan_path):
    old, sys.stdout = sys.stdout, open(os.devnull, 'w')
    try:
        return launch(argparse.Namespace(plan=str(plan_path)))
    finally:
        sys.stdout.close()
        sys.stdout = old


def stop_chains(plan, names):
    for n in names:
        p = chain_dir(plan['root'], n) / 'STOP'
        if not p.exists():
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text('throughput window complete\n')


def reached(plan, name, updates):
    """The chain's boundary N is durable: its commit log covers boundaries 1 to N (module docstring, "Durable
    throughput"). The driver writes a segment's line only after the segment is durable on the root volume. A file
    test (`complete.json` exists and the segment is not mounted) can pass between a scratch segment's unmount and
    the rename of its persisted copy, so it would end the phase on a boundary the index cannot yet read."""
    return committed_through(chain_dir(plan['root'], name)) >= updates


def end_phase(plan, procs, poll):
    """Every chain of the phase goes at once: STOP files (no new segment, no rerun), then w5box kills. A chain
    stopped alone would leave its box a handoff outage that freezes the rest of the node. Returns the chains still
    running after the grace."""
    stop_chains(plan, procs)
    for n, p in procs.items():
        if p.poll() is None and live(plan['root'], n):
            try:
                request(plan, n, 'kill')
            except Stop as exc:
                log(plan['root'], chain=n, event='throughput-kill-failed', reason=str(exc))
    deadline = time.monotonic() + THROUGHPUT_STOP_GRACE
    for p in procs.values():
        while p.poll() is None and time.monotonic() < deadline:
            time.sleep(poll)
    return sorted(n for n, p in procs.items() if p.poll() is None)


def neighbours(plan):
    """A box-subset plan's neighbours (w5box "Box subsets"): populated cgroups under its cgroup root's parent and
    outside it, with their CPU usage, so a phase records what else ran beside it. None for whole-layout plans."""
    if not plan.get('box_slots'):
        return None
    root = Path(plan['cgroup_root'])
    out = {}
    if not root.parent.exists():
        return out
    for dirpath, dirnames, _ in os.walk(root.parent):
        here = Path(dirpath)
        if here == root:
            dirnames[:] = []
            continue
        try:
            procs = (here / 'cgroup.procs').read_text().split()
            usec = int(dict(x.split() for x in (here / 'cpu.stat').read_text().splitlines())['usage_usec'])
        except (OSError, KeyError, ValueError):
            continue
        if procs:
            out[here.as_posix()] = usec
    return out


def neighbour_window(before, after, seconds):
    """CPU used by the neighbours present at both ends of a phase, per wall second (cores busy beside it)."""
    if before is None or after is None:
        return None
    both = sorted(set(before) & set(after))
    used = sum(max(0, after[k] - before[k]) for k in both)
    return {'cgroups': both, 'started': sorted(set(after) - set(before)), 'ended': sorted(set(before) - set(after)),
            'cpu_seconds': used / 1e6, 'cores_busy': used / 1e6 / seconds if seconds > 0 else None}


def run_phase(plan_path, plan, updates, max_wall, spawn=spawn_run, launcher=launch_phase, poll=THROUGHPUT_POLL):
    """One phase: a guard verdict, the launch hold and every chain started; the node runs whole until every box has
    completed N updates (so each box's window has every other box busy), then all chains end together. Supervise
    cycles run throughout without fills (a qualification box holds no filler). A chain that exits before every box
    is done fails the phase."""
    names = sorted(plan['chains'])
    before = time.time()
    beside = neighbours(plan)
    cycle(plan, plan_path, fills=False)  # a guard verdict and admission ceilings before any driver starts
    start = time.time()  # the durable window's common start: before the launch hold and every spawn
    launcher(plan_path)
    procs, peaks, node, short, last = {}, {}, {}, None, time.monotonic()
    try:
        for n in names:
            procs[n] = spawn(plan_path, n, max_wall)
        while True:
            done = {n for n in names if reached(plan, n, updates)}
            if len(done) == len(names):
                break
            # Any exit before every box is done ends the phase: the exited box's handoff outage freezes its peers
            # (one that exits after its own N included).
            gone = sorted(n for n in names if procs[n].poll() is not None)
            if gone:
                short = {n: procs[n].returncode for n in gone}
                break
            sample_memory(plan, peaks, node)
            if time.monotonic() - last >= THROUGHPUT_CYCLE:
                cycle(plan, plan_path, fills=False)
                last = time.monotonic()
            time.sleep(poll)
    finally:
        running = end_phase(plan, procs, poll)
    ended = time.time()
    exits = {n: p.returncode for n, p in procs.items()}
    window = {'names': names, 'updates': updates, 'start': start, 'ended': ended, 'poll': poll,
              'pre_launch': start - before}
    if short:
        raise phase_failure(plan, f'{sorted(short)} exited {short} before every box completed {updates} updates',
                            **window)
    if running:
        raise phase_failure(plan, f'{running} did not end within {THROUGHPUT_STOP_GRACE:g} s of the kill', **window)
    boxes = [box_measurement(plan, n, updates, box_threads(plan, plan['chains'][n]['slot']), peaks.get(n))
             for n in names]
    durable = phase_durable(plan, names, updates, start, boxes, ended, poll, start - before)
    out = {'concurrent_boxes': len(names), 'label': plan['label'], 'plan': pin(plan_path), 'exits': exits,
           'node_memory': node, 'boxes': sorted(boxes, key=lambda b: b['slot']), 'durable': durable}
    if beside is not None:  # absent for whole-layout plans: their records keep their keys
        out['neighbours'] = neighbour_window(beside, neighbours(plan), ended - before)
    return out


def drop_trees(plan):
    """A passing record's qualification chains: their segment trees (regenerable bulk) are removed."""
    removed = 0
    for n in plan['chains']:
        arm_file = plan['arms'][plan['chains'][n]['arm']]['file']['path']
        scratch_root = read(arm_file).get('scratch_root')
        for seg in sorted(chain_dir(plan['root'], n).glob('seg-*')):
            if scratch_root and mounted(seg):  # a scratch segment cut by the phase's end: its RAM bulk goes too
                removed += retention.tree_bytes(seg)
                unmount(seg)
                shutil.rmtree(Path(scratch_root) / n / seg.name, ignore_errors=True)
            if seg.is_dir() and not is_link(seg):
                removed += retention.tree_bytes(seg)
                shutil.rmtree(seg)
    return removed


def throughput_run(plan_path, arm, label, updates, out, counts=None, max_wall=w5box.UNQUALIFIED_MAX_WALL,
                   seed_root=THROUGHPUT_SEED_ROOT, spawn=spawn_run, launcher=launch_phase, poll=THROUGHPUT_POLL,
                   keep_trees=False):
    """`chains.py throughput` (module docstring): phases, measurements, the record. Returns (passed, record)."""
    target = load_plan(plan_path)
    require(arm in target['arms'], f'the plan has no arm {arm}')
    slots = plan_slots(target)
    if counts is None:
        counts = [1, len(slots)] if len(slots) > 1 else [1]
    length = target['arms'][arm]['segment_updates']
    require(updates % length == 0 and updates >= 2 * length,
            f'N must be whole {arm} segments of {length} updates, at least two')
    require(0 < max_wall <= w5box.UNQUALIFIED_MAX_WALL, 'a phase wall cap is at most the unqualified 6 hours')
    root = Path(target['root'])
    require(not (root / 'STOP').exists(), 'a node STOP file is present')
    carried_plan_ok(target)  # carried chains: their trees before the lock and the phase plans
    if any(guarded_entry(c) for c in target['chains'].values()):  # and the record's destinations
        for dest in (Path(out), Path(f'{out}.failed.json')):
            retention.carried_output_unlinked(dest)
    held = lock(root / 'SUPERVISE.lock')
    require(held is not None, 'another supervise holds this node')
    phases, plans, started, failure, failed_durable = [], [], time.time(), None, None
    try:
        node_idle(root)
        target, binding, derived = throughput_plans(plan_path, arm, label, counts, seed_root)
        for path, phase in derived:
            plans.append(phase)
            phases.append(run_phase(path, phase, updates, max_wall, spawn, launcher, poll))
    except Stop as exc:
        if not plans:  # refused before any chain ran
            raise
        failure = f'phase {plans[-1]["label"]}: {exc}'
        failed_durable = getattr(exc, 'durable', None)
    finally:
        tree_ok = carried_tree_still_ok(target)  # a carried plan: its trees again before any closing write
        if tree_ok:
            for phase in plans:
                close_handoffs(phase, root)
        unlock(held)
        require(tree_ok, 'a carried plan\'s tree holds a link after the qualification: nothing more written')
    uname = os.uname() if hasattr(os, 'uname') else None
    meta = {'plan': pin(plan_path), 'label': label, 'arm': arm, 'updates': updates, 'seed_root': seed_root,
            'counts': counts, 'segment_updates': length, 'box_threads': box_threads(target, slots[0]),
            'host_class': target['host_class'], 'hostname': uname and uname.nodename,
            'kernel': uname and uname.release, 'tools': tools_shas(), 'started_unix': started,
            'finished_unix': time.time()}
    try:
        require(failure is None, failure)
        record = throughput_record(binding, phases, meta)
        passed = True
    except Stop as exc:
        record = {'schema': w5box.THROUGHPUT_SCHEMA, 'binding': binding, 'phases': phases, 'qualification': meta,
                  'pass': False, 'why': str(exc), 'identity_differences': identity_differences(phases)}
        if failed_durable is not None:
            record['failed_phase_durable'] = failed_durable
        passed = False
    if passed:
        record['qualification']['removed_tree_bytes'] = 0 if keep_trees else sum(drop_trees(p) for p in plans)
        write(out, record)
    else:
        write(Path(f'{out}.failed.json'), record)
    log(root, event='throughput', arm=arm, label=label, passed=passed, out=str(out))
    return passed, record


def throughput(a):
    require(sys.platform.startswith('linux'), 'the box throughput qualification runs the W5 launcher (Linux only)')
    try:
        counts = [int(x) for x in a.counts.split(',')] if a.counts is not None else None
    except ValueError:
        raise Stop('phase box counts must be comma-separated integers') from None
    passed, record = throughput_run(a.plan, a.arm, a.label, a.updates, a.out, counts, a.max_wall_seconds,
                                    a.seed_root, keep_trees=a.keep_trees)
    print(json.dumps({'pass': passed, 'summary': record.get('summary'), 'why': record.get('why'),
                      'out': a.out if passed else f'{a.out}.failed.json'}, indent=1))
    return 0 if passed else 1


# ---------------------------------------------------------------- mixed occupancy and comparisons (mtg-kernel#600)

MIX_SCHEMA = 'w5-mixed-occupancy/v1'
COMPARE_SCHEMA = 'w5-throughput-compare/v1'
CODE_PINS = ('trainer', 'tools')  # what a code-only comparison lets differ (module docstring, "Comparisons")


def mix_arms(slots):
    """The distinct arms of a slot list, in order of first appearance."""
    return list(dict.fromkeys(slots))


def mix_inputs(plan, label, slots, count, seed_root, serial=None):
    """A mixed run's phase inputs, as `throughput_inputs`: the plan's own inputs with, for a serial phase, one chain
    of `serial` on slot 0, else the arms of slots 0 to count - 1 on those slots; every chain on one seed root, and no
    throughput records."""
    check_pin(plan['inputs'], 'the plan inputs')
    doc = copy.deepcopy(read(plan['inputs']['path']))
    doc['stage'] = '0'
    doc['label'] = f'{label}-{serial.lower()}-solo' if serial else f'{label}-mix{count}'
    arms = [serial] if serial else slots[:count]
    require(NAME.fullmatch(f'{doc["label"]}-s{len(arms) - 1}') is not None,
            f'label {label}: phase and chain names must be lowercase letters, digits and dashes (32 at most)')
    for spec in doc['arms'].values():
        spec.pop('throughput', None)
    doc['chains'] = {f'{doc["label"]}-s{k}': {'arm': a, 'slot': k, 'seed_root': seed_root}
                     for k, a in enumerate(arms)}
    return doc


def mix_plans(plan_path, slots, label, counts, seed_root=THROUGHPUT_SEED_ROOT):
    """The mixed run's phase plans (a serial phase per arm, then each count), each checked to bind exactly what the
    plan launches for every arm it runs, with fresh chains. Returns (plan, bindings per arm, [(path, phase, key)])."""
    plan = load_plan(plan_path)
    arms = mix_arms(slots)
    require(len(arms) >= 2, f'a mixed layout names at least two arms (one arm is `throughput`): {slots}')
    bindings = {}
    for a in arms:
        require(a in MEASURED, f'{a} is not a measured arm')
        bindings[a] = arm_binding(plan, a)
    boxes = bindings[arms[0]]['boxes']
    require(len(slots) == boxes, f'--slots names {len(slots)} boxes; the layout has {boxes}')
    require(counts and counts[0] >= 2 and counts[-1] == boxes and counts == sorted(set(counts)),
            f'mixed phase box counts rise from 2 to every box ({boxes}): {counts}')
    root = Path(plan['root'])
    out = []
    for serial, count in [(a, 1) for a in arms] + [(None, k) for k in counts]:
        doc = mix_inputs(plan, label, slots, count, seed_root, serial)
        for name in doc['chains']:
            require(not chain_dir(root, name).exists(), f'{name} exists: a throughput label is used once')
        inputs_path = root / 'plan' / doc['label'] / 'INPUTS.json'
        write(inputs_path, doc)
        path, phase = make_plan(inputs_path)
        for a in sorted({c['arm'] for c in phase['chains'].values()}):
            require(arm_binding(phase, a) == bindings[a],
                    f'phase {doc["label"]} binds another {a} launch specification')
        out.append((path, phase, {'kind': 'serial', 'arm': serial} if serial else {'kind': 'mix', 'count': count}))
    return plan, bindings, out


def mix_identity_differences(phases):
    """Every box of an arm, in every phase, against that arm's serial box. Different arms are never compared."""
    ref = {}
    for p in phases:
        if p['mix_phase']['kind'] == 'serial' and p['boxes']:
            ref.setdefault(p['mix_phase']['arm'], p['boxes'][0]['identity'])
    out = []
    for p in phases:
        for b in p['boxes']:
            arm = p['arms'][b['chain']]
            want = ref.get(arm)
            if want is None:
                out.append({'chain': b['chain'], 'arm': arm, 'first': None, 'count': None})  # no serial reference
                continue
            diff = sorted(k for k in set(want) | set(b['identity']) if want.get(k) != b['identity'].get(k))
            if diff:
                out.append({'chain': b['chain'], 'arm': arm, 'first': diff[0], 'count': len(diff)})
    return out


def cpu_per_update(boxes):
    return sum(b['ledger_usec'] for b in boxes) / 1e6 / sum(b['updates'] for b in boxes)


def mix_summary(phases, slots):
    """The fixed-mixture numbers of the full-layout phase (the last): its total durable rate and, per arm, the
    durable rate, the boxes' rates against the arm's serial box (interference) and CPU-seconds per update."""
    serial = {p['mix_phase']['arm']: p for p in phases if p['mix_phase']['kind'] == 'serial'}
    full = phases[-1]
    per_arm = {}
    for a in mix_arms(slots):
        alone = serial[a]['boxes'][0]
        boxes = [b for b in full['boxes'] if full['arms'][b['chain']] == a]
        rates = [b['updates_per_wall_second'] for b in boxes]
        d = full['durable']['per_arm'][a]
        per_arm[a] = {'boxes': len(boxes), 'durable_updates_per_hour': d['updates_per_hour'],
                      'durable_updates_per_hour_over_window': d['updates_per_hour_over_window'],
                      'box_updates_per_wall_second': rates, 'box_rate_sum_updates_per_hour': sum(rates) * 3600,
                      'serial_updates_per_wall_second': alone['updates_per_wall_second'],
                      'mean_box_vs_serial': sum(rates) / len(rates) / alone['updates_per_wall_second'],
                      'serial_durable_updates_per_hour': serial[a]['durable']['updates_per_hour'],
                      'cpu_seconds_per_update': cpu_per_update(boxes),
                      'serial_cpu_seconds_per_update': cpu_per_update([alone])}
    return {'boxes': len(full['boxes']), 'durable_updates_per_hour': full['durable']['updates_per_hour'],
            'durable_elapsed_seconds': full['durable']['elapsed_seconds'],
            'completion_skew_seconds': full['durable']['completion_skew_seconds'],
            'box_rate_sum_updates_per_hour': sum(b['updates_per_wall_second'] for b in full['boxes']) * 3600,
            'cpu_seconds_per_update': cpu_per_update(full['boxes']), 'per_arm': per_arm,
            'phases': [dict(row, mix_phase=p['mix_phase']) for row, p in zip(durable_summary(phases), phases)]}


def mix_record(bindings, phases, meta):
    """The `w5-mixed-occupancy/v1` record: outputs equal within each arm and every phase's durable window complete,
    else a Stop."""
    diffs = mix_identity_differences(phases)
    require(not diffs, f'outputs differ within an arm: {diffs}')
    for p in phases:
        d = p['durable']
        require(d.get('complete'), f'phase {p["label"]}: its durable window is incomplete: '
                                   f'{d.get("failures") or d.get("error")}')
    return {'schema': MIX_SCHEMA, 'bindings': bindings, 'phases': phases, 'qualification': meta,
            'summary': mix_summary(phases, meta['slots']), 'pass': True}


def mix_run(plan_path, slots, label, updates, out, counts=None, max_wall=w5box.UNQUALIFIED_MAX_WALL,
            seed_root=THROUGHPUT_SEED_ROOT, spawn=spawn_run, launcher=launch_phase, poll=THROUGHPUT_POLL,
            keep_trees=False):
    """`chains.py throughput-mix` (module docstring, "Mixed occupancy"): phases, measurements, the record. Returns
    (passed, record)."""
    target = load_plan(plan_path)
    require(not target.get('box_slots'), 'throughput-mix measures a plan over the whole layout (no box_slots)')
    slots = list(slots)
    for a in mix_arms(slots):
        require(a in target['arms'], f'the plan has no arm {a}')
    boxes = len(read(target['layout']['path'])['boxes'])
    counts = counts or [boxes]
    lengths = {a: target['arms'][a]['segment_updates'] for a in mix_arms(slots)}
    for a, length in lengths.items():
        require(updates % length == 0 and updates >= 2 * length,
                f'N must be whole {a} segments of {length} updates, at least two')
    require(0 < max_wall <= w5box.UNQUALIFIED_MAX_WALL, 'a phase wall cap is at most the unqualified 6 hours')
    root = Path(target['root'])
    require(not (root / 'STOP').exists(), 'a node STOP file is present')
    carried_plan_ok(target)  # carried chains: their trees before the lock and the phase plans
    if any(guarded_entry(c) for c in target['chains'].values()):  # and the record's destinations
        for dest in (Path(out), Path(f'{out}.failed.json')):
            retention.carried_output_unlinked(dest)
    held = lock(root / 'SUPERVISE.lock')
    require(held is not None, 'another supervise holds this node')
    phases, plans, bindings, started, failure, failed_durable = [], [], {}, time.time(), None, None
    try:
        node_idle(root)
        target, bindings, derived = mix_plans(plan_path, slots, label, counts, seed_root)
        for path, phase, key in derived:
            plans.append(phase)
            measured = run_phase(path, phase, updates, max_wall, spawn, launcher, poll)
            phases.append(dict(measured, mix_phase=key,
                               arms={n: c['arm'] for n, c in sorted(phase['chains'].items())}))
    except Stop as exc:
        if not plans:  # refused before any chain ran
            raise
        failure = f'phase {plans[-1]["label"]}: {exc}'
        failed_durable = getattr(exc, 'durable', None)
    finally:
        tree_ok = carried_tree_still_ok(target)  # a carried plan: its trees again before any closing write
        if tree_ok:
            for phase in plans:
                close_handoffs(phase, root)
        unlock(held)
        require(tree_ok, 'a carried plan\'s tree holds a link after the qualification: nothing more written')
    uname = os.uname() if hasattr(os, 'uname') else None
    meta = {'plan': pin(plan_path), 'label': label, 'slots': slots, 'updates': updates, 'seed_root': seed_root,
            'counts': counts, 'segment_updates': lengths, 'box_threads': box_threads(target, 0),
            'host_class': target['host_class'], 'hostname': uname and uname.nodename,
            'kernel': uname and uname.release, 'tools': tools_shas(), 'started_unix': started,
            'finished_unix': time.time()}
    try:
        require(failure is None, failure)
        record = mix_record(bindings, phases, meta)
        passed = True
    except Stop as exc:
        record = {'schema': MIX_SCHEMA, 'bindings': bindings, 'phases': phases, 'qualification': meta,
                  'pass': False, 'why': str(exc), 'identity_differences': mix_identity_differences(phases)}
        if failed_durable is not None:
            record['failed_phase_durable'] = failed_durable
        passed = False
    if passed:
        record['qualification']['removed_tree_bytes'] = 0 if keep_trees else sum(drop_trees(p) for p in plans)
        write(out, record)
    else:
        write(Path(f'{out}.failed.json'), record)
    log(root, event='throughput-mix', slots=slots, label=label, passed=passed, out=str(out))
    return passed, record


def throughput_mix(a):
    require(sys.platform.startswith('linux'), 'the mixed occupancy run uses the W5 launcher (Linux only)')
    counts = [int(x) for x in a.counts.split(',')] if a.counts else None
    passed, record = mix_run(a.plan, [s.strip() for s in a.slots.split(',')], a.label, a.updates, a.out, counts,
                             a.max_wall_seconds, a.seed_root, keep_trees=a.keep_trees)
    print(json.dumps({'pass': passed, 'summary': record.get('summary'), 'why': record.get('why'),
                      'out': a.out if passed else f'{a.out}.failed.json'}, indent=1))
    return 0 if passed else 1


def record_arms(record):
    q = record['qualification']
    return mix_arms(q['slots']) if record['schema'] == MIX_SCHEMA else [q['arm']]


def phase_key(record, phase):
    """A phase's place in its run, the same in every record of one workload."""
    if record['schema'] == MIX_SCHEMA:
        k = phase['mix_phase']
        return f'serial-{k["arm"]}' if k['kind'] == 'serial' else f'mix-{k["count"]}'
    return f'p{phase["concurrent_boxes"]}'


def record_workload(record):
    """(workload, code) of a passing box-throughput or mixed record, read from its phase plans with every file
    checked against its pin. The workload is what a code-only comparison holds fixed: the run parameters, the layout
    bindings, the phase inputs without their label, chains, trainer and throughput records, the content pins of the
    files those name, and the arm files without their trainer and tool pins. The code is what it lets differ."""
    q = record['qualification']
    bindings = record['bindings'] if record['schema'] == MIX_SCHEMA else {q['arm']: record['binding']}
    work = {'schema': record['schema'],
            'environment': {k: q.get(k) for k in ('hostname', 'kernel')},
            'run': {k: q.get(k) for k in ('arm', 'slots', 'updates', 'seed_root', 'counts', 'segment_updates',
                                          'box_threads', 'host_class')},
            'layout': {a: {k: b.get(k) for k in ('host_class', 'positions_sha256', 'cores_per_box', 'boxes', 'arm',
                                                 'binary_sha256')} for a, b in sorted(bindings.items())},
            'inputs': None, 'pins': None, 'arms': {}}
    code = None
    for phase in record['phases']:
        check_pin(phase['plan'], f'{q["label"]}: phase {phase["label"]} plan')
        plan = load_plan(phase['plan']['path'], check=False)  # a rebuilt trainer is code: only its pin is read
        check_pin(plan['inputs'], f'{q["label"]}: phase {phase["label"]} inputs')
        inputs = {k: v for k, v in read(plan['inputs']['path']).items() if k not in ('label', 'chains', 'trainer')}
        inputs['arms'] = {a: {k: v for k, v in s.items() if k != 'throughput'} for a, s in inputs['arms'].items()}
        pins = {k: plan[k]['sha256'] for k in ('python', 'container_tool', 'base', 'layout')}
        pins['frozen'] = plan['frozen']['sha256'] if plan['frozen'] else None
        here = {'trainer': plan['trainer']['sha256'], 'tools': plan['tools']}
        require(work['inputs'] in (None, inputs) and work['pins'] in (None, pins) and code in (None, here),
                f'{q["label"]}: its phases were planned from different inputs or code')
        work['inputs'], work['pins'], code = inputs, pins, here
        for a, spec in sorted(plan['arms'].items()):
            check_pin(spec['file'], f'{q["label"]}: phase {phase["label"]} arm file {a}')
            doc = {k: v for k, v in read(spec['file']['path']).items() if k not in CODE_PINS}
            require(work['arms'].setdefault(a, doc) == doc, f'{q["label"]}: its phases ran different {a} arm files')
    return work, code


def diff_paths(a, b, path=''):
    """The dotted paths at which two JSON documents differ (lists compare whole)."""
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in sorted(set(a) | set(b), key=str):
            out += diff_paths(a.get(k), b.get(k), f'{path}.{k}' if path else str(k))
        return out
    return [] if a == b else [path or '.']


def identity_map(record):
    return {phase_key(record, p): {b['slot']: b['identity'] for b in p['boxes']} for p in record['phases']}


def parity_differences(ref, other, who):
    """Each chain's identity rows against the reference record's at the same phase and slot."""
    out = []
    for key in sorted(set(ref) | set(other)):
        a, b = ref.get(key, {}), other.get(key, {})
        for slot in sorted(set(a) | set(b)):
            x, y = a.get(slot) or {}, b.get(slot) or {}
            diff = sorted(k for k in set(x) | set(y) if x.get(k) != y.get(k))
            if diff or not x or not y:
                out.append({'record': who, 'phase': key, 'slot': slot, 'first': diff[0] if diff else None,
                            'count': len(diff)})
    return out


def record_rates(record):
    """The full-layout phase's durable rates, total and per arm, and its CPU-seconds per update."""
    full = record['phases'][-1]
    d = full.get('durable') or {}
    require(d.get('complete'), f'{record["qualification"]["label"]}: the full-layout phase has no complete durable '
                               f'window (records from before mtg-kernel#602 have none)')
    arm_of = full.get('arms') or {b['chain']: record['qualification']['arm'] for b in full['boxes']}
    out = {'durable_updates_per_hour': d['updates_per_hour'], 'cpu_seconds_per_update': cpu_per_update(full['boxes'])}
    for a in record_arms(record):
        boxes = [b for b in full['boxes'] if arm_of[b['chain']] == a]
        out[f'{a}.durable_updates_per_hour'] = d['per_arm'][a]['updates_per_hour']
        out[f'{a}.cpu_seconds_per_update'] = cpu_per_update(boxes)
    return out


def separated(base, cand):
    return min(cand) > max(base) or max(cand) < min(base)


def spread_verdict(base, cand):
    """Higher or lower only when the ranges separate and the medians differ by more than the larger range (an effect
    smaller than the run-to-run spread is inconclusive), with at least two records a side."""
    if len(base) < 2 or len(cand) < 2:
        return 'too few samples'
    effect = statistics.median(cand) - statistics.median(base)
    spread = max(max(base) - min(base), max(cand) - min(cand))
    if separated(base, cand) and abs(effect) > spread:
        return 'higher' if effect > 0 else 'lower'
    return 'inconclusive'


def compare_metric(base, cand, *, schedule_valid=True):
    """One metric's samples, medians, ranges and verdict. `separation_p` is the chance that run-to-run noise alone
    separates the two sides this completely (exchangeable records: 2 / C(n_b + n_c, n_b); 1/3 for one A-B-B-A)."""
    bm, cm = statistics.median(base), statistics.median(cand)
    verdict = spread_verdict(base, cand)
    if not schedule_valid and verdict != 'too few samples':
        verdict = 'inconclusive'
    return {'baseline': base, 'candidate': cand, 'baseline_median': bm, 'candidate_median': cm,
            'candidate_over_baseline': cm / bm if bm else None, 'baseline_range': [min(base), max(base)],
            'candidate_range': [min(cand), max(cand)],
            'separation_p': 2 / math.comb(len(base) + len(cand), len(base))
            if schedule_valid and separated(base, cand) else None,
            'verdict': verdict}


def comparison_timestamp(value):
    return value if type(value) is int or (type(value) is float and math.isfinite(value)) else None


def comparison_schedule(records):
    """Chronological order and whether the runs form complete counterbalanced blocks."""
    if any(r['started_unix'] is None for r in records):
        return None, False
    ordered = sorted(records, key=lambda r: r['started_unix'])
    order = ''.join('A' if r['side'] == 'baseline' else 'B' for r in ordered)
    valid = (bool(order) and len(order) % 4 == 0
             and all(order[i:i + 4] in ('ABBA', 'BAAB') for i in range(0, len(order), 4))
             and all(r['finished_unix'] is not None and r['finished_unix'] >= r['started_unix'] for r in ordered)
             and all(a['finished_unix'] <= b['started_unix'] for a, b in zip(ordered, ordered[1:])))
    return order, valid


def compare_records(baselines, candidates):
    """`chains.py throughput-compare` (module docstring, "Comparisons"): (passed, report) for the baseline and
    candidate record paths of one workload. A workload that differs, or a side whose records ran different code,
    stops; outputs that differ fail the report, which then has no speed metrics."""
    require(baselines and candidates, 'a comparison needs baseline and candidate records')
    sides = [('baseline', p) for p in baselines] + [('candidate', p) for p in candidates]
    recs = [read(p) for _, p in sides]
    schemas = {r.get('schema') for r in recs}
    require(len(schemas) == 1 and schemas <= {w5box.THROUGHPUT_SCHEMA, MIX_SCHEMA},
            f'the records are not all of one throughput record schema: {sorted(map(str, schemas))}')
    require(all(r.get('pass') is True for r in recs), 'only passing records are compared')
    works = [record_workload(r) for r in recs]
    for (_, path), (work, _) in zip(sides, works):
        diff = diff_paths(works[0][0], work)
        require(not diff, f'{path}: a code-only comparison holds the workload fixed; it differs in {diff}')
    code = {}
    for (side, path), (_, c) in zip(sides, works):
        require(code.setdefault(side, c) == c, f'{path}: the {side} records ran different code')
    seen_plans = {}
    for (_, path), record in zip(sides, recs):
        for phase in record['phases']:
            digest = phase['plan']['sha256']
            require(digest not in seen_plans,
                    f'{path}: phase {phase["label"]} reuses a measured phase plan from {seen_plans.get(digest)}; '
                    'independent samples require distinct runs')
            seen_plans[digest] = str(path)
    maps = [identity_map(r) for r in recs]
    parity = []
    for (_, path), m in zip(sides[1:], maps[1:]):
        parity += parity_differences(maps[0], m, str(path))
    records = [{'side': side, 'record': pin(path), 'label': r['qualification']['label'],
                'started_unix': comparison_timestamp(r['qualification'].get('started_unix')),
                'finished_unix': comparison_timestamp(r['qualification'].get('finished_unix'))}
               for (side, path), r in zip(sides, recs)]
    order, schedule_valid = comparison_schedule(records)
    report = {'schema': COMPARE_SCHEMA,
              'records': records, 'order': order, 'schedule_valid': schedule_valid,
              'workload': {k: works[0][0][k] for k in ('schema', 'environment', 'run', 'layout')},
              'code': dict(code, differs=diff_paths(code['baseline'], code['candidate'])),
              'parity': {'pass': not parity, 'differences': parity}, 'metrics': None}
    if parity:
        report.update({'pass': False, 'why': 'outputs differ; a candidate that is not exact is not compared for speed'})
        return False, report
    rates = [record_rates(r) for r in recs]
    report['metrics'] = {n: compare_metric([x[n] for (s, _), x in zip(sides, rates) if s == 'baseline'],
                                           [x[n] for (s, _), x in zip(sides, rates) if s == 'candidate'],
                                           schedule_valid=schedule_valid)
                         for n in rates[0]}
    report['pass'] = True
    return True, report


def throughput_compare(a):
    passed, report = compare_records(a.baseline, a.candidate)
    write(a.out, report)
    print(json.dumps({'pass': passed, 'order': report['order'], 'schedule_valid': report['schedule_valid'],
                      'code_differs': report['code']['differs'],
                      'parity': report['parity']['pass'], 'why': report.get('why'),
                      'verdicts': {n: m['verdict'] for n, m in (report['metrics'] or {}).items()}, 'out': a.out},
                     indent=1))
    return 0 if passed else 1


def stage0_exit(records, r_nom_usec=None):
    """Section 6's Stage 0 exit numbers from box throughput records (reported, never decided here)."""
    arms, shapes = {}, set()
    for rec in records:
        try:
            w5box.require_throughput(rec, rec['binding'])
            threads = rec['qualification']['box_threads']
        except (w5box.Refusal, KeyError, TypeError, IndexError) as exc:
            raise Stop(f'not a passing w5-box-throughput/v1 record: {exc}')
        b = rec['binding']
        require(b['arm'] in MEASURED and b['arm'] not in arms, f'a second record of arm {b["arm"]}, or not an arm')
        shapes.add((b['host_class'], b['positions_sha256'], b['cores_per_box'], b['boxes']))
        full, serial = rec['phases'][-1]['boxes'], rec['phases'][0]['boxes'][0]
        rates = [x['ledger_usec'] / x['seconds'] for x in full]
        arms[b['arm']] = {
            'box_cpu_usec_per_wall_second_mean': sum(rates) / len(rates),
            'box_cpu_usec_per_wall_second_min': min(rates),
            'in_box_utilization_mean': sum(rates) / len(rates) / 1e6 / threads,
            'in_box_utilization_min': min(rates) / 1e6 / threads,
            'in_box_utilization_serial': serial['ledger_usec'] / serial['seconds'] / 1e6 / threads,
            'updates_per_wall_second_per_box': sum(x['updates'] / x['seconds'] for x in full) / len(full),
            'updates_per_cpu_second': sum(x['updates'] / (x['ledger_usec'] / 1e6) for x in full) / len(full),
            'box_threads': threads, 'boxes': b['boxes'], 'cores_per_box': b['cores_per_box'],
            'memory_peak_bytes_max': max([x.get('memory_peak_bytes') or 0 for x in full]) or None,
            'node_mem_available_min_bytes': (rec['phases'][-1].get('node_memory') or {}).get('mem_available_min_bytes'),
            'binding': b}
    require(len(shapes) == 1, 'the records measure different hosts or box layouts')
    host, _, cores, boxes = shapes.pop()
    if r_nom_usec is None:
        require('C' in arms, 'R_nom needs --r-nom-usec or a C record')
        r_nom_usec = arms['C']['box_cpu_usec_per_wall_second_mean'] * C_WALL
        r_source = 'provisional: the C record\'s mean full-node box CPU rate x the 7-day C wall'
    else:
        require(r_nom_usec > 0, 'R_nom must be positive')
        r_source = 'given'
    days = {}
    for name, arm in sorted(arms.items()):
        if name not in ('X8', 'XS'):  # the W5 X projections and response (C and the extra C-recipe arms are not X)
            continue
        arm['projected_days_to_r_nom'] = r_nom_usec / arm['box_cpu_usec_per_wall_second_mean'] / retention.DAY
        arm['projected_days_slowest_box'] = r_nom_usec / arm['box_cpu_usec_per_wall_second_min'] / retention.DAY
        days[name] = arm['projected_days_to_r_nom']
    reading = None
    if days:
        worst = max(days.values())
        if worst <= X_CAP_DAYS:
            reading = {'branch': 'launch', 'text': f'every measured X arm projects at most {X_CAP_DAYS:g} days'}
        elif worst <= RESPONSE_CAP_DAYS:
            cap = math.ceil(RESPONSE_CAP_FACTOR * worst)
            reading = {'branch': 'cap', 'x_cap_days': cap,
                       'text': f'the X cap becomes ceil({RESPONSE_CAP_FACTOR:g} x {worst:.3f}) = {cap} days'}
        elif cores == 2:
            reading = {'branch': 'widen', 'text': 'every box widens to 3 cores (4 boxes per node); Stage 0 '
                                                  'remeasures'}
        else:
            reading = {'branch': 'stop', 'text': f'the worst X arm projects {worst:.3f} days at {cores}-core boxes: '
                                                 'W5 stops for a design amendment'}
        reading.update(worst_arm=max(days, key=days.get), worst_days=worst)
    return {'schema': STAGE0_EXIT_SCHEMA, 'host_class': host, 'cores_per_box': cores, 'boxes': boxes,
            'r_nom_usec': r_nom_usec, 'r_nom_source': r_source, 'arms': arms, 'declared_response_reading': reading,
            'x_arms_not_measured': [a for a in ('X8', 'XS') if a not in arms],
            'note': 'Reported for the lead, who applies the declared response at freeze. A single-arm full node '
                    'stands in for Stage 1\'s mixed node.'}


def stage0_exit_cmd(a):
    report = stage0_exit([read(p) for p in a.record], a.r_nom_usec)
    report['records'] = [pin(p) for p in a.record]
    write(a.out, report)
    print(json.dumps({k: report[k] for k in ('r_nom_usec', 'r_nom_source', 'declared_response_reading',
                                             'x_arms_not_measured')}, indent=1))
    return 0


# ---------------------------------------------------------------- main

def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='cmd', required=True)
    sub.add_parser('plan').add_argument('--inputs', required=True)
    p = sub.add_parser('run')
    p.add_argument('--plan', required=True)
    p.add_argument('--chain', required=True)
    p.add_argument('--qualification')
    p.add_argument('--max-wall-seconds', type=float)
    p.add_argument('--accept-lower-bound')
    sub.add_parser('launch').add_argument('--plan', required=True)
    p = sub.add_parser('supervise')
    p.add_argument('--plan', required=True)
    p.add_argument('--loop', type=float, nargs='?', const=SUPERVISE_EVERY, default=None)
    p.add_argument('--guard-only', action='store_true',
                   help='recovery mode: refresh the indexes and publish the guard; no retention, deletion or pair step')
    sub.add_parser('status').add_argument('--plan', required=True)
    p = sub.add_parser('end')
    p.add_argument('--plan', required=True)
    p.add_argument('--chain', required=True)
    p.add_argument('--reason', required=True)
    p.add_argument('--boundary', type=int)
    p = sub.add_parser('carry')
    p.add_argument('--manifest', required=True)
    p.add_argument('--boundary', type=int, required=True)
    p.add_argument('--objects', required=True)
    p.add_argument('--out', required=True)
    p = sub.add_parser('repin')
    p.add_argument('step', choices=('begin', 'end', 'abort', 'confirm'))
    p.add_argument('--plan', required=True)
    p.add_argument('--chain', required=True)
    p.add_argument('--request')
    p.add_argument('--hold-first', action='store_true',
                   help='end: hold after the first segment on the new trainer until `repin confirm`')
    p = sub.add_parser('segcheck')
    p.add_argument('--plan', required=True)
    p.add_argument('--arm', required=True, choices=sorted(ARMS))
    p.add_argument('--out', required=True)
    p = sub.add_parser('clean-fillers')
    p.add_argument('--plan', required=True)
    p.add_argument('--apply', action='store_true')
    p = sub.add_parser('throughput')
    p.add_argument('--plan', required=True)
    p.add_argument('--arm', required=True, choices=MEASURED)
    p.add_argument('--label', required=True)
    p.add_argument('--updates', type=int, required=True)
    p.add_argument('--out', required=True)
    p.add_argument('--counts')
    p.add_argument('--max-wall-seconds', type=float, default=w5box.UNQUALIFIED_MAX_WALL)
    p.add_argument('--seed-root', default=THROUGHPUT_SEED_ROOT)
    p.add_argument('--keep-trees', action='store_true')
    p = sub.add_parser('throughput-mix')
    p.add_argument('--plan', required=True)
    p.add_argument('--slots', required=True)
    p.add_argument('--label', required=True)
    p.add_argument('--updates', type=int, required=True)
    p.add_argument('--out', required=True)
    p.add_argument('--counts')
    p.add_argument('--max-wall-seconds', type=float, default=w5box.UNQUALIFIED_MAX_WALL)
    p.add_argument('--seed-root', default=THROUGHPUT_SEED_ROOT)
    p.add_argument('--keep-trees', action='store_true')
    p = sub.add_parser('throughput-compare')
    p.add_argument('--baseline', action='extend', nargs='+', required=True)
    p.add_argument('--candidate', action='extend', nargs='+', required=True)
    p.add_argument('--out', required=True)
    p = sub.add_parser('stage0-exit')
    p.add_argument('--record', action='append', required=True)
    p.add_argument('--r-nom-usec', type=int)
    p.add_argument('--out', required=True)
    p = sub.add_parser('_drive')
    for flag in ('--arm-file', '--chain', '--seed-root', '--state', '--ledger-source'):
        p.add_argument(flag, required=True)
    p = sub.add_parser('_filler')
    for flag in ('--arm-file', '--seed-root', '--slot', '--seq'):
        p.add_argument(flag, required=True)
    p = sub.add_parser('_replay')
    p.add_argument('--plan', required=True)
    p.add_argument('--dir', required=True)
    a = ap.parse_args(argv)
    if a.cmd == 'run' and (a.qualification is None) != (a.max_wall_seconds is None):
        ap.error('--qualification and --max-wall-seconds go together')
    try:
        if a.cmd == 'plan':
            path, plan = make_plan(a.inputs)
            print(json.dumps({'plan': path.as_posix(), 'chains': sorted(plan['chains']), 'pairs': plan['pairs'],
                              'xs_recipe_differences': plan['xs_recipe_differences']}, indent=1))
            return 0
        return {'run': run, 'launch': launch, 'supervise': supervise, 'status': status, 'end': end_cmd,
                'carry': carry_cmd, 'repin': repin_cmd,
                'segcheck': segcheck, 'clean-fillers': clean_fillers, 'throughput': throughput,
                'throughput-mix': throughput_mix, 'throughput-compare': throughput_compare,
                'stage0-exit': stage0_exit_cmd, '_drive': drive, '_filler': filler,
                '_replay': replay_cmd}[a.cmd](a)
    except Stop as exc:
        print(f'refused: {exc}', file=sys.stderr)
        return w5box.EXIT_REFUSED


if __name__ == '__main__':
    raise SystemExit(main())
