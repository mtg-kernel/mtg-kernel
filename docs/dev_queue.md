# Queue an ordinary build or test

Use one reviewed copy of `python/tools/dev_queue.py` from any checkout,
including Spellbench. Run it from the directory where the command should run.
It adds a memory, disk and compiler check to [host slots](host_slots_v1.md).
It never replaces a timed reservation, an experiment launcher or a required
owner check. Installing the adapter and enrolling launchers are separate
operator decisions. This repository change enables neither on a live host.

## Submit and inspect

After enrollment, set `DEV_QUEUE` to the absolute path of that copy. Use
native Python 3.11 or newer in the host's process namespace. For example,
from a kernel checkout in PowerShell, with illustrative requests only,

```powershell
python -I -B $env:DEV_QUEUE --lane tools --work-id queue-tests --cores 1 --ram-mib 512 --commit-mib 512 --write-mib work=64 --max-seconds 120 --wait-timeout 300 --stop-file .\STOP -- python -I -B -m unittest discover -s python/tests -p test_dev_queue.py
python -I -B $env:DEV_QUEUE --status
```

Use the same command prefix and a different work ID from a second checkout.
Supply the actual command after `--`. No shell interprets it. The CPU
scheduler sets affinity and BelowNormal priority, monitors the process tree,
and applies its kill policy to this claim at `--max-seconds`. Allow time for
setup, verification, process startup and helpers. Physical return can take
longer than the deadline. Leave out `--wait-timeout` for immediate admission
or refusal. A positive wait budget covers resource and CPU contention.
Existing launchers can retain `--wait` with that positive budget,
`--priority below_normal` and `--on-overdue kill`. Preserve required CPU
restrictions with `--core-pool` and `--pool-reason` together. Timing runs
keep their separate launcher. `--cwd` also sets the base for relative STOP
paths and Cargo inputs. Let the queue assign the claim ID.

Use foreground commands that stay in the scheduler's containment boundary.
On Linux that is a process group. Do not run programs that detach helpers
or move them to other groups.

Declare peak RAM and commit for the whole tree. Repeat `--write-mib name=N`
for every volume that can grow, including scratch, logs and build output.
Include turnover. A zero declares no growth. Pass `--build-jobs N` for every
compiler invocation, including wrappers. The default is zero. The adapter
sets `CARGO_BUILD_JOBS` for builds. Other programs and wrappers must honor
their declared budgets. Admission checks cannot enforce OS memory or write
quotas. Supply each applicable `--stop-file`. A STOP blocks admission and
launch. Keep the job's own runtime STOP handling and all existing limits.

The child inherits standard input and output. Queue events are unbuffered
JSON lines on standard error alongside child diagnostics. Closing the event
pipe cannot replace the command's status. Match `admitted` to `released`
by ID. The latter reports the actual exit status, `run_seconds` through
return and `total_seconds` including the queue. Initial `queued_seconds`
ends at the resource grant. Measure time to a verified result across **all**
attempts, including failed checks, interrupted work and waiting. A fast
admission or a cache hit alone says nothing about the test result. Before
launch, `no_room` is exit 3 and `refused` is exit 6. A child can also return
those codes, so keep the events with its output.

Allow the enclosing shell time for the queue wait, runtime, physical
return and cleanup. A supervisor can wait up to 30 seconds for a ledger
writer after returning its CPUs. Keep it running through cleanup.
Release requires deleting the matching active row in the original ledger.
If that cannot be confirmed, `cleanup_failed` carries the request ID
and exit status instead of `released`. Preserve the output and ask the
operator to reconcile the hold. An exit without a matching release does
not establish cleanup. Never resubmit a command on that basis.

An I/O error writing or publishing an optional cache receipt after a
successful postflight emits `cache_error` without replacing the command's
result. Only a completely written and closed receipt can be published.
Check the receipt before relying on reuse. A changed input during a run
still invalidates the result.

An immediate-mode wrapper can pass `--no-room-token` with a fresh
`uuid.uuid4().hex` for each call. Treat exit 3 as a capacity refusal only
when the same invocation emits a JSON event with `no_room` and the exact
`not_started` token on standard error. This also covers capacity lost
between grant and dispatch. No automatic retry occurs. A missing token or
a real command's exit 3 is never evidence of a prelaunch refusal.
If a retry receipt cannot be checked, `retry_error` preserves exit 3.
Keep the evidence and stop. Only a confirmed nonlaunch after successful
cleanup permits a retry.
On Linux a negative `exit_code` identifies the terminating signal. The
launcher propagates that signal to its own caller after cleanup.
On Windows the release event preserves the complete unsigned 32-bit status.
Some shells display its signed equivalent.

## Operator setup

Agree on one immutable copy of the three `dev_queue*.py` modules and the
adjacent compatible `host_slots_v1.py`, one host identity, and the existing
absolute slots root. Follow the platform and filesystem requirements in the
[host slots guide](host_slots_v1.md). Use host-native, stable local storage
with SQLite locking. Never point a Linux process at Windows records. Do not
nest claims or change a running job's launcher.

By default the host owner supplies `<HOST>.slots/dev-queue.json` beside
the existing slots configuration. This example is for an isolated host.
Choose actual reserves and compiler restrictions with the operators. All
sizes are integer MiB. Each volume names an existing directory on a
distinct device.

```json
{
  "version": 1,
  "ram_reserve_mib": 4096,
  "commit_reserve_mib": 4096,
  "build_jobs": 4,
  "volumes": {
    "system": {"path": "C:/", "reserve_mib": 15360},
    "work": {"path": "N:/", "reserve_mib": 61440}
  },
  "compiler_locks": ["N:/locks/compile.lock", "N:/locks/compile2.lock"],
  "cargo_cache": "N:/private-builds"
}
```

The compiler limit is 0 to 4 jobs in total, with each request bounded by its
CPU count. Set it to zero on a host closed to compilation. Optional external
compiler markers are read only. Their presence, including a directory, blocks
builds. An uncertain parent fails closed. Their absence cannot prove a host
is free or acquire an external lock. Retain any required exclusive placement.

### Separate installation

The operator can keep the queue's policy, SQLite ledger and retry receipts
in one private local directory while using the original CPU scheduler and
its existing registry. Use this layout only in the absence of a policy and
ledger at the default location. All enrolled versions must point at the
same state directory. There is no per-request override.

From the directory of the reviewed installation, with the correct CPU
client and host identity already selected, the operator can create a
`dev-queue-site.json` beside `dev_queue.py`. In this example `state` is the
absolute path of an existing directory with its own `dev-queue.json`.

```python
import json
from pathlib import Path
import dev_queue as queue
from dev_queue_resources import directory_identity

binding = dict(version=queue.version(), cpu=directory_identity(queue.slots.slots_dir()),
               state=directory_identity(Path(state)))
with Path("dev-queue-site.json").open("x", encoding="utf-8") as out:
    json.dump(binding, out)
```

The version hashes the bytes of the three adapter modules and the CPU
client. The binding also pins both directory identities. Keep the package
and binding immutable. Verify `--status` from each caller's environment.
An unavailable or redirected directory, a different CPU root, a changed
module or a conflicting default policy prevents submission. Fix the
installation without starting a new ledger or bypassing the queue.

### Admission and mixed clients

Each request gets a separate row in `dev-queue.sqlite3`. Waiting rows and
CPU tickets reserve no memory, storage or compiler jobs. The adapter checks
before requesting CPUs and serializes grants after CPU placement. The final
check and process creation share the CPU mutex. The launcher closes its
read-only database connection before probing capacity. A lost race returns
CPUs before waiting again. A prelaunch refusal can retry with the remaining
wait budget only when the launcher confirms it never started the command.
The release event links to the new request ID. On Windows each retry gets
a fresh supervisor so the previous job's affinity cannot constrain its
placement. The launcher verifies its actual affinity before starting work.
CPU ordering stays with host slots. Resource waits do not hold a place in
that CPU queue. Timed work, including a partial reservation, blocks new
grants through this adapter.

An active reservation counts once per ID even if its lane or job name
matches another. Suspended and draining work stays charged. By default the
checks subtract full active demand from available RAM, commit and free space on
the requested write volumes, then protect the configured reserves. This
conservative estimate can count memory or space already in use twice.
Windows uses `GlobalMemoryStatusEx`. Linux uses `MemAvailable` and
`CommitLimit - Committed_AS`. Only use a host where those readings cover
the participating processes and no tighter container limit applies.

On a native 64-bit Windows host the operator may set
`"windows_rustc_memory": true` in the policy. Use this only for whole-tree
peak declarations that include the compiler. Without it, a compiler already
using 19 GiB of a 24 GiB RAM allowance costs another 24 GiB of free RAM.
With it, a successful measurement reserves the remaining 5 GiB for growth.
The commit check has its own availability, peak and reserve. Its credit
is limited to the same resident portion of the compiler's private commit.
Untouched commit can be released and restored between samples without a
page fault. Free space, compiler capacity, locks and the new request are
always charged in full.

This second check runs only on a memory shortfall with one active foreground
build launched through this queue. Legacy and pinned builds always keep their
full reservations. It needs one `rustc.exe` in the verified tree, a live claim, ordered
process births, unchanged ancestry and matching affinity. It holds the
process handles across fresh system readings and requires stable private
working set, private commit and page fault counters. It never sums workers
or reuses a sample. Missing Windows counters, ambiguous ownership, a changing
sample or a process exit give no credit. Each admission stage checks again,
including immediately before launch. These observations are sequential.
Keep all existing runtime guards in place.
Drain the queue before changing the policy.

An existing CPU claim outside the adapter blocks new work unless the operator
declares it by its exact 32-character claim ID. For fixed incumbents use
the policy's `legacy` object keyed by that ID.
Each value contains `pid`, `creation_time`, `lane` and `work_id` copied from
the claim plus `demand` with `ram_mib`, `commit_mib`, `writes_mib` (a volume
to MiB object) and `build_jobs`. Use only verified ceilings. A later claim
needs its own declaration. An older client can still start after the check.
External compiler markers and whole-host locks can also change independently
of the CPU mutex. Coordinate all launchers before relying on shared
capacity. Keep current guards during migration. Never infer safety from
a lane name.

For changing incumbents the policy can name an existing absolute
`legacy_dir` on a configured volume. Publish the same declaration as
`<id>.json` there, once, under the CPU admission mutex. Verify the active
claim and owner's bounds first. Publish a complete file without replacing
an existing one. Keep it immutable. A claim cannot have both kinds of
declaration. Each decision reads only the entries for current CPU claims.
This lets a waiting command see a newly declared peer without a policy
change. Historical entries never reserve resources.

### Verify adoption and roll back

Set `receipts_dir` to a separate existing absolute directory on a configured
volume to record launches. After the requested process starts, the adapter
writes `<id>.json` with the ID, lane, work ID, CPUs, process ID, UTC time,
adapter version and policy digest. It omits arguments and environment.
Keep receipts private and budget space for the queue's own small writes.

For each eligible command, match that receipt to the host's `admit`,
`start` and `end` events and the owner's result. Compare the installed
version and policy with `--status`. A provisional CPU grant can end with
a null exit before any start. A CPU start alone can be the dispatch
helper. Investigate missing, incomplete or conflicting evidence with
the owner. A receipt write failure is reported as `unrecorded` and does
not change the command's exit status. Never launch a duplicate to obtain
a missing receipt. Account for older clients and exceptions individually.

To roll back, pause new submissions to the affected version. Have owners
account for outstanding requests and actual returns, then point callers at
the previous verified installation and its same ledger. If no compatible
version exists, coordinate the original launchers after drain. Preserve
receipts and any uncertain holds. There is no automatic fallback.

Drain first before changing policy. Missing or inconsistent records, an
unknown owner or a policy change can stop admission. `--status` reads the
ledger without deleting records. A dead waiter with no claim can be dropped
on a later check. An interrupted active owner leaves a hold. Preserve the
ledger and job evidence. Have the host owner check the process tree, claims,
compiler markers and actual return. Only after all users have drained and
every interrupted owner is accounted for may the operator archive the
closed ledger and any SQLite sidecars together and start a fresh ledger.
Never clear another client's markers or reclaim by age.

## Repeat a Cargo test

Direct Cargo commands require an existing private `cargo_cache` directory on
a declared write volume, even for a cold build. Keep it outside the checkout
and separate from pinned outputs. Allow for a full cold build on every run.

```powershell
python -I -B $env:DEV_QUEUE --lane tools --work-id repeat-lib --cores 2 --build-jobs 2 --ram-mib 8192 --commit-mib 12288 --write-mib work=8192 --write-mib system=512 --max-seconds 3600 --cargo-cache -- cargo test --locked --lib
```

Use direct `cargo build`, `check`, `test` or `clippy` with `--locked` or
`--frozen`. Let the queue supply the target, build directory and job count.
By default it creates a fresh directory. Opt in to reuse with `--cargo-cache`
only for a self-contained, clean Git workspace with tracked inputs, no
ignored files, stable tools and immutable dependencies. Use a filesystem
that supports hard links. For external build inputs, custom wrappers, a
changing workspace or untracked configuration, use a cold build. Never
modify a workspace or target during a run.

Reuse checks the checkout path, commit, tracked bytes, Cargo configuration,
tool versions, build flags and compiler environment. Each generation has a
digest of its output files. The adapter consumes a matching receipt before
running Cargo again. A changed output blocks reuse. A failure, interruption
or overdue return publishes no new receipt. A successful return can publish
only after the process tree has drained. The test executable still runs on
a warm build. Preserve failed generations for inspection. Cleanup follows
the host's existing output retention rules.

The isolated Python tests exercise admission and real child processes. On
GitHub-hosted runners they also build a dependency-free crate offline, run
a warm test, deliberately fail a warm test, then verify a rebuild after
failure and after a source change. For a separately authorized local compiler
slot the same fixture can be selected with `MTG_DEV_QUEUE_CARGO_SMOKE=1`.
