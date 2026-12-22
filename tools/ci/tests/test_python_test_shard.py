"""The real shard runner must run every discovered case exactly once across each system."""
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "python" / "tools"))
import run_python_test_shard as shard  # noqa: E402


class PythonShardTests(unittest.TestCase):
    def test_both_systems_partition_discovery_including_the_two_long_tests(self):
        ids = sorted([*shard.SLOW_SECONDS, *(f"test_example.Suite.test_{i:04d}" for i in range(2400))])
        for count, windows in ((2, False), (5, True)):
            owners = shard.shard_indices(ids, count, windows)
            groups = [[name for name, owner in zip(ids, owners, strict=True) if owner == i] for i in range(count)]
            self.assertTrue(all(groups))
            self.assertEqual(sorted(name for group in groups for name in group), ids)
            if count == 2:
                self.assertEqual(groups, [ids[::2], ids[1::2]])
            else:
                slow = {owners[ids.index(name)] for name in shard.SLOW_SECONDS}
                self.assertEqual(len(slow), 2)
                self.assertTrue(slow.isdisjoint({0, 2}))
                self.assertEqual(len(groups[0]), min(map(len, groups)))

    def test_windows_fills_every_shard_without_either_slow_name(self):
        ids = [f"test_{i:04d}" for i in range(2410)]
        owners = shard.shard_indices(ids, 5, True)
        self.assertEqual(set(owners), set(range(5)))
        self.assertEqual(len(owners), len(ids))
        self.assertEqual(owners, shard.shard_indices(ids, 5, True))

    def test_one_slow_name_still_leaves_an_ordinary_case_on_every_shard(self):
        for slow in shard.SLOW_SECONDS:
            with self.subTest(slow=slow):
                ids = sorted([slow, "a", "b", "c", "d", "e"])
                owners = shard.shard_indices(ids, 5, True)
                ordinary = [owner for name, owner in zip(ids, owners, strict=True) if name != slow]
                self.assertCountEqual(ordinary, range(5))

    def test_too_few_cases_still_fail_on_an_empty_shard(self):
        cases = [unittest.FunctionTestCase(lambda: None) for _ in range(4)]
        args = ["runner", "--shard-count", "5", "--shard-index", "4", "--windows-tools"]
        with patch.object(sys, "argv", args), patch.object(unittest.TestLoader, "discover", return_value=cases):
            with self.assertRaisesRegex(SystemExit, "shard 4/5 selected no tests"):
                shard.main()

    def test_the_windows_tools_need_shard_two(self):
        with self.assertRaisesRegex(ValueError, "shards 0 and 2"):
            shard.shard_indices(["one", "two"], 2, True)
