# Paired PPO replication and follow-up decisions, draft v1

**Decision requested on design only.** No launch, expenditure or held-out
evaluation is authorized here. [RL 06](https://github.com/mtg-kernel/mtg-kernel/issues/1235)
pins the historical inputs and lists the missing receipts. This is a
methodological replication of the earliest reported checkpoint. It tests
the encoder and network together. The newer direct graph is a separate arm.

## What would count as replication?

* Start the historical entities and net-8 arms from scratch on the nine
  Pauper lists. Use six independent training seeds paired across arms,
  alternate arm order, match deals, seat schedules and opponent draws.
  Preserve each seat's combat presentation. Use Adam at 0.0001, PPO clip 0.2,
  two passes of 64-decision minibatches, GAE (1, 0.9), value weight 0.5,
  entropy weight zero and 30/50/20 self, previous and g115. Recover or
  explicitly fix all other settings before execution, including first-block
  opponents, openings, agent randomness, dropout, rebinding and vocabularies.
* **Primary** is entities minus net-8 mean game score against Basilisk 2 at
  block 50 (81,000 completed training games each). Win 1, draw ½, loss 0.
  No search. The fixed development panel uses 81 ordered matchups, 12 deals
  each, both seats with seat 0 starting. Match hands and libraries in player
  roles before swapping seats. Repeat for Basilisk 1 and g115 as secondary
  checks. g115 participates in training. No claim of unseen decks.
* Also evaluate the last complete, recoverable checkpoint by four hours
  (at most 50 blocks), counting allocation through startup, collection,
  learning and durable publication. Record actual elapsed time, utilization,
  phase costs, games and decisions. Charge evaluation separately. No
  selection by score. Pair hardware, CPU allocation and batch semantics.
* Report every seed and matchup by seat. Average paired differences equally
  across the six seeds. Enumerate all 46,656 ordered bootstrap resamples
  of training pairs for a descriptive central 95% interval. Use a two-sided
  exact sign test dropping ties for the primary direction. Six is the minimum
  that can reach 5% two-sided (all six favor entities gives 1/32). Declare
  directional support only then. Report mixed signs as inconclusive. Inference
  is conditional on these development deals. No claim about effect size from
  the sign test, and limited precision with six seeds.
* Twelve runs total 972,000 training games and at most 139,968 evaluation
  games before replay. [Published times](https://github.com/WillWroble/MageZero/blob/34de896779b0a610b79df1404dd04be4bda0b0ba/docs/magezero-gnn-spec.md#L165-L178)
  imply roughly 75 GPU-hours for training alone. Proposed ceilings are 10
  device-hours per training run, 36 more in total for evaluation and replay.
  Stop on a ceiling, resource guard, unsupported state, illegal choice,
  recovery failure or replay mismatch. Retain all failures. No partial
  aggregate. A void attempt requires a separately recorded restart within
  authority. Require a qualified launcher, one deterministic primary-store
  replay and independent design and result reviews. Exclude CP7.

## Analysis and next decisions

Run `python -I -B python/tools/paper_paired_ppo_v1.py` for the exact draft
schedule. Add one exported panel JSON file for offline analysis. The
[synthetic fixture](../../python/tests/test_paper_paired_ppo_v1.py) gives the input shape.
Use one trusted export per opponent and budget. Bind each to the qualified
protocol, opponent, allocation and scheduled cases. Compare the returned
history digest across all six reports. Export the ordered training schedule
digest independently of model choices. Deal hashes cover the full initial
deal in role order. Digest equality checks consistency. Authenticating the
underlying run and opponent stays with the harness. Outputs use integer
fractions [numerator, denominator]. Exit 1 reports an incomplete panel.
Invalid inputs including non-natural game rows exit 2.

1. [Pool](https://github.com/mtg-kernel/mtg-kernel/issues/1237) — use all nine
   lists for replication only. For fresh scaling runs, hold out whole
   unordered matchups in both orientations and audit exposure first. Both
   lists must train elsewhere. Defer list and card generalization pending
   independent legal lists, duplicate clustering and a separate exposure audit.
2. [Scaling](https://github.com/mtg-kernel/mtg-kernel/issues/1238) — conditional
   on replication, use six fresh paired seeds. Compare the same reference at
   50 and 100 blocks, width 128 versus 256 and a broader eligible pool at
   50 blocks, then zero versus 512 search transitions on identical weights.
   Freeze an eligible split, inputs, comparable time budget and secondary
   controls before that separate decision. No extrapolation beyond two points.
3. [Large run](https://github.com/mtg-kernel/mtg-kernel/issues/1239) — defer.
   No candidate yet combines reviewed scaling results with measured sustainable
   training, transfer, storage, publication and restart on eligible hardware.
