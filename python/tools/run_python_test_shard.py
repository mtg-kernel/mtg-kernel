"""Run one deterministic shard of the Python test suite.

The full suite is discovered exactly like ``python -m unittest discover -s
python/tests``, flattened to individual test cases, and ordered by stable test
id. By default shards interleave cases by index. Windows CI also accounts
for the tools suites and two long tests. Any discovery error or empty shard
fails closed.
"""

from __future__ import annotations

import argparse
import sys
import unittest


def flatten(suite: unittest.TestSuite) -> list[unittest.TestCase]:
    cases: list[unittest.TestCase] = []
    for entry in suite:
        if isinstance(entry, unittest.TestSuite):
            cases.extend(flatten(entry))
        else:
            cases.append(entry)
    return cases


# Windows job logs from run 51028518101. The other tests averaged 0.73 s.
SLOW_SECONDS = {
    "test_trainer.TrainerTest.test_os_exit_crash_boundaries_recover_to_old_or_new_complete_head": 386,
    "test_trainer.TrainerTest.test_fresh_update_zero_hard_death_matrix_recovers_and_continues": 298,
}


def shard_indices(ids: list[str], count: int, windows_tools: bool) -> list[int]:
    """One owner per sorted case. Keep execution in ID order even when placing long tests first."""
    if not windows_tools:
        return [i % count for i in range(len(ids))]
    if count < 3:
        raise ValueError("The Windows tools steps require shards 0 and 2")
    # W5 runs on shard 0, G(i) and top-level tools on shard 2. Use integer
    # centiseconds so ties always break the same way on every runner.
    loads = [0] * count
    loads[0], loads[2] = 58600, 30800
    owners = [0] * len(ids)
    order = sorted(range(len(ids)), key=lambda i: -SLOW_SECONDS.get(ids[i], 0))
    # Tool costs alone can leave a shard empty. Reserve one ordinary case per
    # shard from the end so the remaining cases keep their placement order.
    ordinary = 73
    for target in range(count):
        if not order or ids[order[-1]] in SLOW_SECONDS:
            break
        owners[order.pop()] = target
        loads[target] += ordinary
    for i in order:
        target = loads.index(min(loads))
        owners[i] = target
        loads[target] += 100 * SLOW_SECONDS[ids[i]] if ids[i] in SLOW_SECONDS else ordinary
    return owners


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shard-index", type=int, required=True)
    parser.add_argument("--shard-count", type=int, required=True)
    parser.add_argument("--windows-tools", action="store_true", help="Balance with the Windows CI tools steps")
    parser.add_argument("--tests-dir", default="python/tests")
    arguments = parser.parse_args()

    if arguments.shard_count < 1:
        raise SystemExit("shard-count must be at least 1")
    if not 0 <= arguments.shard_index < arguments.shard_count:
        raise SystemExit("shard-index must be in [0, shard-count)")

    loader = unittest.TestLoader()
    discovered = loader.discover(start_dir=arguments.tests_dir)
    if loader.errors:
        for error in loader.errors:
            print(error, file=sys.stderr)
        raise SystemExit("test discovery reported errors")

    cases = flatten(discovered)
    if not cases:
        raise SystemExit(f"no tests discovered under {arguments.tests_dir}")
    for case in cases:
        if case.__class__.__module__.startswith("unittest.loader"):
            raise SystemExit(f"discovery produced a loader failure: {case.id()}")

    cases.sort(key=lambda case: case.id())
    owners = shard_indices([case.id() for case in cases], arguments.shard_count, arguments.windows_tools)
    selected = [case for case, owner in zip(cases, owners, strict=True) if owner == arguments.shard_index]
    if not selected:
        raise SystemExit(
            f"shard {arguments.shard_index}/{arguments.shard_count} selected no tests"
        )

    print(
        f"shard {arguments.shard_index}/{arguments.shard_count}: "
        f"{len(selected)} of {len(cases)} tests"
    )

    suite = unittest.TestSuite(selected)
    runner = unittest.TextTestRunner(verbosity=2)
    result = runner.run(suite)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    sys.exit(main())
