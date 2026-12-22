"""The real shard runner must run every discovered case exactly once across each system."""
import sys
import unittest
from pathlib import Path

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

    def test_the_windows_tools_need_shard_two(self):
        with self.assertRaisesRegex(ValueError, "shards 0 and 2"):
            shard.shard_indices(["one", "two"], 2, True)
