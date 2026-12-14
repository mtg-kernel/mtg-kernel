# Does the historical entities advantage repeat?

**Draft for Jack.** I recommend nine fresh seed pairs, with eight positive
differences required for support. This is a design proposal. No launch,
spending, deck holdout or new model evaluation follows from this document.

The [first published comparison](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/docs/entities-matched-ppo-findings.md#L44-L64)
used one training seed per arm. The historical
[scorer](https://github.com/WillWroble/mtg-kernel/blob/440881b7cae58c325ade56a5b772ef0b5166ec34/python/tools/entities_compare_v1.py#L443-L463)
counts a draw as half a win. Our primary endpoint is the difference in
that score, entities minus net-8 against Basilisk 2 at block 50, after
81,000 completed training games. Also report outright win rates. The
effect includes the earlier encoder, network and training settings.
The new direct graph in [RL 05](https://github.com/mtg-kernel/mtg-kernel/issues/1234)
is a different experiment.

| Candidate | Rule for positive evidence | Chance of meeting it if each pair favors entities with probability 0.90 | Training games | Evaluation games at most | Nominal training GPU-hours | Proposed all-in device-hour limit |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Recommended | at least 8 of 9 | 77.5% | 1,458,000 | 209,952 | 112.5 | 234 |
| Lower cost | 6 of 6 | 53.1% | 972,000 | 139,968 | 75 | 156 |

Sensitivity uses independent pairs and no ties. The 0.90 is an illustration.
There is no estimate of seed variance from one pair. Cost uses the reported
[per-block times](https://github.com/WillWroble/MageZero/blob/34de896779b0a610b79df1404dd04be4bda0b0ba/docs/magezero-gnn-spec.md#L165-L178).
The nine-pair schedule below is the proposed version. Choose one design and
freeze it before seeing a result. The six-pair option requires its own frozen
schedule and threshold before use. Never continue six to nine based on scores.

## Fixed comparison

* Run arms serially on one qualified device with the same reserved CPU cores,
  worker counts, batching and durability. Alternate the first arm by training
  seed, starting with net-8. Pair deal seeds, seat assignments, starting seats
  and opponent kinds across arms. Freeze the [settings](paper_paired_ppo_settings_v1.md)
  and the actual executable and input hashes before launch.
* At each budget play all 81 ordered matchups, 12 fixed development seeds
  each, learner in P0 then P1. Starting seat is the parity of zero-based
  deck indices plus repeat. Reuse the panel across training seeds, arms,
  budgets and opponents. Verify hands and ordered libraries separately at
  each orientation. Seat swaps sharing a seed can produce different deals.
  No search. Basilisk 1 and g115 are secondary. g115 also appears in training.
* The time endpoint takes the last complete, recoverable publication at or
  before four hours, capped at block 50. Include startup through publication,
  with [RL 01](https://github.com/mtg-kernel/mtg-kernel/issues/1230) phase
  accounting. Record actual device and host allocation, completed games,
  decisions, occupancy, updates and elapsed time. Bill evaluation separately.
* Pair is the unit of inference. Average the nine score differences equally,
  conditional on the fixed deals. Report the exact two-sided sign p-value
  dropping ties for the primary comparison only. Eight positives and one
  negative give 5/128. Require eight positives out of **all nine** for support,
  or eight negatives for reversal. Other results are inconclusive. Also
  report the central seed-resampling percentiles descriptively, with all
  387,420,489 ordered resamples counted by multiplicity. The percentiles have
  no guaranteed interval coverage at this sample size.

## Stopping and accounting

Classify interruptions at occurrence, before any panel scores. No evaluation
until all training runs finish successfully. A failed run stops the study.
A documented environmental interruption may void an attempt, with at most
one same-seed restart per arm and seed within authority. Retain every attempt.
Ten hours per training attempt and 234 device-hours across preflight, training,
voids, evaluation and replay are ceilings, subject to any lower authorized
limit. These figures authorize zero spending. Qualify the device against
the slower arm before starting. A slower-than-planned host can hit the limit.

Stop on a resource guard, illegal decision, unsupported case, non-natural
ending, failed recovery, replay mismatch or ceiling. Keep the observations
and reason, with no study aggregate. Require one deterministic primary-store
replay including optimizer state and independent result review. Exclude CP7.

## Offline verification

Run `python -I -B python/tools/paper_paired_ppo_v1.py` for the draft plan.
The SHA-256 of the output without its final newline is
`6acb82043c0670c6a65e4c4e8c74aa25432e0b7b16d88e53052a561ed0d98fc2`.
The [synthetic fixture](../../python/tests/test_paper_paired_ppo_v1.py) shows the export shape.
The order digest covers 50 LF-terminated compact JSON lists of proposed
training units. Each unit specifies learner deck, opponent deck, deal seed,
starting seat and opponent kind. Expand each into P0 and P1 in that order.

Supply a trusted JSON export per budget and opponent. One file checks a
single panel. Pass all six together for the study. Each repeats the same
study-wide costs and training history, including every attempt and 900
distinct checkpoint identities. The deal digest covers both initial hands
and ordered libraries keyed by learner deck, opposing deck, seed and learner
seat. The harness must authenticate the records, enforce actual serial order,
freeze timing and prevent evaluation during training. Digests alone verify
consistency. Fractions are [numerator, denominator]. Exit 1 means stopped
or incomplete. Exit 2 means invalid input.

## Later decisions

1. [Pool](https://github.com/mtg-kernel/mtg-kernel/issues/1237) uses all nine
   lists for the historical question. Before a separate scaling launch, hold
   out unordered matchups in both orientations. Audit the full exposure path
   first. Leave unseen-list and unseen-card tests for separately qualified lists.
2. [Scaling](https://github.com/mtg-kernel/mtg-kernel/issues/1238) requires
   a positive primary mean and support above. An inconclusive or reversed
   result stops this proposal. With fresh pairs, compare the same run at 50
   and 100 blocks, width 128 versus 256 at 50, broader eligible pool at 50,
   and 0 versus 512 search transitions on identical weights. Freeze a separate
   split, primary and uncertainty rule for each contrast and a multiplicity
   plan before any run. Two points support a local difference only.
3. [Large run](https://github.com/mtg-kernel/mtg-kernel/issues/1239) should
   wait. Selection, sustainable throughput, transfer, recovery and budget
   still need evidence for the same eligible configuration.
