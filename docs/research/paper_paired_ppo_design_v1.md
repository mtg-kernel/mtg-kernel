# Does the historical entities advantage repeat?

**Design decision, 14 December 2026.** Use nine independent training pairs
and require at least eight positive differences. Label this a **rerun under
declared settings**. There is no authority to launch, spend or expose held-out
data. The six-pair alternative was considered and declined.

**Initialization and optimization.** The research owner selected seeded
starts and pair-specific optimizer randomness for both learners. The published
launcher gives net-8 fixed weights and uses counters alone for minibatch
order. This rerun uses the [trainer-seeded V4 initializer](paper_paired_ppo_settings_v1.md#check-the-starting-weights)
and supplies the pair seed to both the entity constructor and the feature
embeddings, replacing the embedding default of zero. Both arms derive
shuffle keys from the pair, block and epoch. Orders depend on each arm's
decision count. Each entity learner keeps its own dropout stream across
updates. Report these differences with the comparison. It cannot isolate
architecture.

| Pairs | Positive pairs required | Support if q = 0.90 | If q = 0.75 | Training games | Max eval games | Nominal training GPU-hours | Proposed safety ceiling in device-hours |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 9 | 8 | 77.5% | 30.0% | 1,458,000 | 209,952 | 112.5 | 234 |
| 6 | 6 | 53.1% | 17.8% | 972,000 | 139,968 | 75 | 156 |

Here q is the chance a pair favors entities, illustrated without ties.
The [original report](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/docs/entities-matched-ppo-findings.md#L55-L64)
has one pair, so seed variation is unknown. Nominal hours use its approximate
block times. The proposed safety ceiling would stop the study. The allocation is zero.
Never add pairs based on scores.

**Primary question.** Does the historical entities package beat net-8
against Basilisk 2 at block 50 (81,000 completed training games per arm)?
Use [historical game score](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_compare_v1.py#L472-L491),
one for a win and half for a draw. Report outright wins too. The
[settings](paper_paired_ppo_settings_v1.md) include differences in encoding,
architecture and regularization. Exact replication would require the original records. The canonical graph
is separate.

**Pairing.** Run serially on the same qualified device with fixed cores,
workers and batching. Alternate first arm by seed, starting with net-8.
Pair training schedules. Reuse one development panel across seeds, arms,
opponents and budgets. Play all 81 ordered matchups, 12 deal seeds and
both learner seats. Starting seat is the parity of both deck indices plus
repeat. Match hands and libraries within each orientation. No search.
Basilisk 1, g115 and the last recoverable checkpoint by four hours up to
block 50 are secondary. g115 also appears in training. Count startup through
publication per [RL 01](https://github.com/mtg-kernel/mtg-kernel/issues/1230).

**Analysis.** Report each seed, matchup and seat. Average paired score
differences equally across seeds, conditional on the fixed deals. Report
the primary two-sided exact sign p-value excluding ties. Eight positives
and one negative give 5/128. Count ties against the threshold in either
direction. Eight negatives mean reversal. An inconclusive result leaves a
moderate advantage plausible. The central seed-resampling percentiles count
all 387,420,489 ordered resamples by multiplicity and are descriptive.

**Stops.** Allow at most ten device-hours per training attempt. Charge
preflight, voids, evaluation and replay to the study ceiling. Classify
interruptions at occurrence. A documented environmental void allows one
same-seed restart from scratch per run with a new clock inside existing
authority. Retain and bill every attempt. Any failure, guard, ceiling,
unsupported or illegal case, non-natural ending or replay mismatch stops the
study without an aggregate. Finish all training and confirm enough time remains
for the frozen evaluation and replay estimates before scoring. Freeze all
six exports and final costs before analysis. Require independent design and
result reviews and one deterministic primary-store replay with optimizer
state. Exclude CP7.

**Follow-up decision.** For [scaling](https://github.com/mtg-kernel/mtg-kernel/issues/1238)
require support and a positive primary mean. Stop this proposal after
inconclusive or reversed results. Use fresh seeds and separately reviewed
[matchup holdouts](https://github.com/mtg-kernel/mtg-kernel/issues/1237).
The [weeklong run is deferred](paper_large_run_decision_v1.md) until the
same configuration has throughput, recovery and budget evidence.
