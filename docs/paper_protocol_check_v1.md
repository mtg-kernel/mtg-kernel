# Burn and Rally through two Spellbench v2 adapters

Four **unrated interface checks** completed naturally and replayed on the
same engine. The checks cover a common policy and two exact public deck
lists. The deals differ, including between engines. Use the
[matched Burn opening](paper_gorge_prefix_v1.md) for the separate question
of what two menus offer in the same position.

| Engine | P0 | Groups | Steps | Priority | Choice | Candidate rows | Singletons | Pass only |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Kernel | Burn | 151 | 163 | 119 | 44 | 690 | 2 | 0 |
| Kernel | Rally | 144 | 169 | 120 | 49 | 718 | 2 | 0 |
| gorge | Burn | 547 | 563 | 520 | 43 | 929 | 416 | 414 |
| gorge | Rally | 454 | 464 | 425 | 39 | 780 | 313 | 309 |

P1 has the other deck. Each row used a fresh engine and fresh seats, then
repeated from reset with the same inputs. The host checked 1,359 steps in
1,296 completed decision groups. All four passed. There were zero caps,
forfeits, halts, validation violations or replay discrepancies. Each original
appears once in the table. Exclude the separate 300-step capped
minihost recording. There is no model, learned strength estimate, throughput
measurement or rating here. The pass counts describe these trajectories
only. Filtering singletons from training can change the state distribution
if it also changes the action stream.

## Reproduce on an admitted host

Use a clean [Spellbench checkout](https://github.com/jackmaiorino/spellbench/tree/676ce9a1260d742d914bf62ff3e9c759d5cb231a)
and the pinned Windows x64 files below. The check works in memory with
the built-in [uniform 2.0.0](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/python/spellbench/builtins/uniform.py)
on both seats. Run the offline tests on Python 3.11 or newer. The live
check used Python 3.14.3, one assigned CPU core and no GPU. Apply local
host and storage rules. This program makes no reservations.

```sh
python -I -B python/tools/paper_protocol_check_v1.py \
  --spellbench /path/to/spellbench \
  --bridge /path/to/agent_bridge_v1.exe --catalog /path/to/pauper-v2-omen-92ec2393.json \
  --gorge /path/to/spellbench-gorge-env-windows-amd64.exe --registry /path/to/registry.gob.gz
python -B -m unittest discover -s python/tests -p test_paper_protocol_check_v1.py
```

* [Kernel v2 release manifest](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/benchmarks/pauper-kernel-v2/runs/2026-10-10/manifest.json)
  binds the bridge and catalog at 92ec2393d. The ordinary adapter declares
  automatic mana payment. No known-card export switch is added.
* [gorge runtime 130](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/docs/gorge-computehost-requalification-20261007.md)
  at 0be859f98 uses gorge 26257e0eda17 and the local registry compiled
  from Forge 95f04e8a04c8. The registry and binaries are external inputs.
  The [adapter](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/engines/gorge/README.md)
  adds atomic casts under `-auto-pay`. Triggered costs retain manual
  choices. Check the autopay version string **and** a null payment default.
* The [checker](../python/tools/paper_protocol_check_v1.py) pins SHA-256
  for all four files and the sorted, LF-normalized Spellbench Python
  sources and top-level Kernel adapter modules. Use trusted installations.
  The [receipt](../data/paper_v1/protocol_check_v1.json) gives the exact
  engine, rules and card pool identifiers, profile hashes, public test
  commitments, game IDs, counts and digests. The deck IDs bind every copy
  in the [catalog comparison](../data/paper_v1/gorge_burn_prefix_v1.json).
  The receipt contains no player observations, registry data or trained weights.

For each engine take the SHA-256 bytes of the ASCII string
`paper-protocol-check-v1/kernel` or `paper-protocol-check-v1/gorge` as
a public test vector. Use the [v2 derivation](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/python/spellbench/run_secret.py)
at index 0 for Burn in P0 and 1 for Rally in P0. The host supplies the
per-seat seeds, configured bot seed zero. Lists are visible, P0 starts,
mulligans are off, and there are no extensions or search. The audit checks
the viewer, the length of the actor's hand against its count, and redaction
of the other hand on every prompt. This leaves other zones and indirect
information leaks outside the hand check.

Each step consumes a SplitMix64 draw, including forced Pass. In addition
to the [host validator and adjudication](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/python/spellbench/host/game.py),
check that every selected ID is the expected index and the echoed semantics
match that row. This check reuses the bot's random number implementation.
Hash the step number, actor, context, full ordered candidate
list and selection together as canonical JSON. Hash the concatenation of
those 32-byte step hashes for the menu digest. Compare this and the host
game digest across fresh executions. The host checks its own completed
group count against the terminal message. The [game digest](https://github.com/jackmaiorino/spellbench/blob/676ce9a1260d742d914bf62ff3e9c759d5cb231a/python/spellbench/digests.py)
covers the terminal outcome and winner. This checks the protocol boundary.
A bug in a rules engine could still offer an illegal move consistently.

Use 120 s startup and engine response timeouts, 60 s game start and
decision timeouts, 600 s banks and 2 s increments. Cap games at 10,000
groups and 100,000 steps, and seats at 500 decisions per turn, 4,999
decisions per game and 49,999 steps per game. Include failures in the
report. Never replace a deal. Any missing game, forfeit, cap, halt, timeout,
projection error, mismatch or violation invalidates the check. An interrupted
process supplies no receipt. Restart at the same four identities.

The `--preflight` option checks files, profiles, both deck assignments and
resets only. A full match prints canonical JSON with SHA-256
`348c349596460b449f3136f4285b475931d325ae8e70816d698b304c3114dd80` excluding the final newline.
A completed report with an exclusion or changed witness exits 1. Treat
any process failure or missing report as incomplete.

During development the initial preflight incorrectly required the same
payment declaration on both engines. The first audit then looked for a
nested terminal result. It excluded all four despite the host reporting
natural endings. With the top-level terminal fields checked, the same
four game and menu digests passed unchanged. Both cases have offline
regressions.

The published [XMage traces](https://github.com/mtg-kernel/mtg-kernel/blob/c762e22b9b5b9efdb15154a12ab13031783533bd/docs/spellbench_trace_eligibility_v1.md)
have a different scope. Ordinary Kernel and XMage v2 still share no format.
These Pauper checks neither qualify XMage nor establish checkpoint transfer.
Keep all boards, qualification and publication rules separate.
