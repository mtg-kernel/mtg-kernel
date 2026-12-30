# Supervising the paired PPO rerun

The [supervisor](../../python/tools/paper_supervisor_v1/control.py)
runs one CUDA worker at a time. The operator must have separate authority
for the requested scope, host, duration and cost. An output directory or a
checksum alone conveys no permission. Use a local private filesystem.
Keep the manifest, endpoints, observations, seeds, logs and raw exports private.

## Qualify a device

Reserve the CPU and GPU through the host scheduler. Place `python` and
`python/tools` from one checkout on `PYTHONPATH`. Use Python 3.11 or newer
with CUDA PyTorch, NumPy, Git and `nvidia-smi`. Use an explicit physical
CUDA ordinal. Supply the default Pauper trainer and the
[verified g115 checkpoint](paper_ppo_bindings_v1.md).

The operator seals one UTF-8 manifest with sorted keys, compact separators
and a final LF. Retain its SHA-256 separately. These are the
[required fields](../../python/tools/paper_supervisor_v1/control.py).

| Field | Contents |
| --- | --- |
| `schema`, `scope` | `paper-supervisor/v1`, `qualify` |
| `operator`, `authorization` | Operator and reference to the scope decision |
| `placement` | `candidates`, `choice`, `turnaround`. Include host checks, build and input provenance, projected recovery time and cost |
| `binary`, `binary_sha256`, `opponents` | Absolute executable path, pinned digest and a map from `g115` to the absolute rebound path |
| `device`, `output`, `stops` | For example `cuda:0`, a new absolute directory and a list of absolute stop paths |
| `disk_floor_bytes`, `memory_floor_bytes`, `min_gpu_free_mib` | Free space, available RAM and commit, available device memory at entry |
| `max_output_bytes`, `tensor_bytes` | Directory budget and learner input budget including the live batch |
| `max_job_ms`, `max_total_ms` | Wall limits for each job and the full allocation, including the probe |

```sh
python -B -m paper_supervisor_v1 probe "$manifest" --sha256 "$pin"
python -B -m paper_supervisor_v1 qualify "$manifest" --sha256 "$pin" --probe-sha256 "$probe"
```

Use the digest printed by the first command as `probe`. Two fresh
processes regenerate the first registered pair. Each reads 256 opening
menus per arm without taking an action. They compare frozen scores in
chunks of 1, 16, 64, 128 and 256, using relative tolerance 0.0001 and
absolute tolerance 0.00001. A fixed disposable minibatch goes through
both optimizer passes, serialization and readback at each width. The
compressed training inputs must produce the same bytes as the original
arrays. The sum of elapsed times across both arms and
both passes selects one width. The native first packet is common to all
widths. This measures opening throughput only.

The sealed allocation binds both digests, the selected width, CPU
affinity and GPU identity. The supervisor charges worker startup and
publication. It monitors resources, deadlines and stop files independently
of any blocking collector call. A failure stops the run. A file left
between publication and acknowledgement is unconfirmed. Preserve it
and the logs. Never infer success from a checkpoint alone.

The first registered seed is shared with the eventual study. Each arm
plays 1,620 games and updates once. A new process replays that block,
compares every receipt and state byte and loads the endpoint. Only
`qualified.json` confirms both arms. Keep all costs and discard the
qualification weights from study consideration. This tests neither
a distinct prior-block opponent nor a 50-block trajectory.

The [row store](../../python/tools/paper_ppo_v1/retained.py) compresses
only the learner's canonical input arrays after scoring. It expands one
vocabulary chunk or one complete minibatch at a time. The input limit
counts both retained payloads and expanded arrays. The separate system
memory check covers object overhead, allocator use and working buffers.

## A stopped qualification

An optional positive integer `cuda_allocator_mib` bounds the native PyTorch
allocator in every worker, including both probes and replay. The worker
rounds allocation sizes into four divisions per power of two and starts
reclaiming idle blocks at a threshold of 0.7. The receipt binds the policy.
Progress records separate active, cached plus active, and peak active bytes.
The host checks remain necessary for driver allocations and other processes.

To verify just the unfinished arm after a resource stop, preserve the original
directory and issue a fresh `qualify` manifest with a `recheck` object.
Set `arm`, `allocation` (absolute path to the earlier `allocation.json`),
`allocation_sha256` and `prior_preflight_ms` covering all prior work. Keep
the same limits. Repeat both opening probes. The supervisor checks the
original allocation, device, starts, trainer, binary, packets, synthetic
updates and runtime settings except the supervisor and allocator. It uses
the original width and ordinal. Only the named arm plays and updates,
starting over from the registered seed. Verify the fresh charge receipt
and `recheck.json` alongside the original arm's acknowledgements. This mode
cannot publish `qualified.json` or qualify a study.

## Separately authorized study

The study requires qualification on the intended Linux host with
directory sync, both Basilisk files,
and a new manifest with scope `study`. Add `study.qualification` and
`study.qualification_sha256` for the same runtime and allocation,
`prior_preflight_ms` covering all earlier attempts across directories
and hosts (including failed probes and external setup), a frozen `reserve_tail_ms`
for evaluation and replay, and `opponent_sha256` mapping opponent names
to their signed configuration digests. Run the probe on this manifest
and use `study` in place of `qualify` only after study authorization.

[Serial execution](../../python/tools/paper_supervisor_v1/study.py)
uses all 18 regenerated starts. Each block consumes the two required
predecessors. After training, replay the first pair and run both seats of
the development panel for each selected checkpoint. A shared endpoint
has one evaluation per opponent. Read the six exports only through the
completed index. Verify their hashes before [reconciliation](paper_paired_ppo_design_v1.md).
The supervisor reports no scores. Keep each `charge-*.json` receipt,
including stops, to reconcile device time against the allocation ledger.
Account for any hard kill or unrecorded interval from the scheduler.

Only during an active study training block can the operator classify
an external interruption. Atomically place a private JSON file named
`block-ORDINAL-ATTEMPT-BLOCK.void.json` beside that job's log. Include
`operator`, `allocation_sha256` (the file digest of `allocation.json`),
`job` (the three integers in filename order) and a nonempty `incident`.
The supervisor bills the attempt and restarts from the same initial
parameters at most once. Existing or late notices, a second interruption,
resource stops and ordinary errors halt the study.
