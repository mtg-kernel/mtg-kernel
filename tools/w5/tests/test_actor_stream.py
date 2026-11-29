"""The transport may lose a host between any two payload bytes."""
import hashlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import actor_stream as actor


class ActorStreamTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.episodes = [{"id": "first", "seed": 4}, {"id": "second", "seed": 9}]
        self.stage = actor.Stage(Path(tmp.name) / "stage", {"episodes": self.episodes},
                                 0, 2, actor.Budget(6))

    def frame(self, slot, data, retry=0):
        return {"slot": slot, "length": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                "seed": actor.seed_for(self.episodes[slot], retry), "retry": retry}

    def test_disconnected_peer_restarts_shard_in_another_order(self):
        first = self.frame(0, b"abc", retry=1)
        second = self.frame(1, b"def")
        self.stage.record(io.BytesIO(b"def"), second)
        with self.assertRaises(EOFError):
            self.stage.record(io.BytesIO(b"a"), first)
        self.assertEqual(self.stage.budget.remaining, 3)
        self.stage.record(io.BytesIO(b"abc"), first)
        self.stage.record(io.BytesIO(b"def"), second)
        ledger = json.dumps({"entries": [{"slot": 0, "attempt": 1}]})
        pins = [{"path": f"episode-{slot:04}.json", "sha256": h["sha256"]}
                for slot, h in enumerate([first, second])]
        receipt = {"shard": {"first_slot": 0, "schedule_episodes": 2}, "trajectories": pins,
                   "complete": True, "behavior_state_sha256": "state",
                   "non_natural_ledger": {"sha256": hashlib.sha256(ledger.encode()).hexdigest()}}
        self.stage.finish({"receipt": receipt, "state": "state", "ledger": ledger})
        self.assertEqual(self.stage.budget.remaining, 0)
        self.assertEqual([(self.stage.directory / p["path"]).read_bytes() for p in pins],
                         [b"abc", b"def"])

    def test_conflict_corruption_seed_and_staging_bound(self):
        frame = self.frame(0, b"abc")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            self.stage.record(io.BytesIO(b"bad"), frame)
        with self.assertRaisesRegex(ValueError, "seed"):
            self.stage.record(io.BytesIO(b"abc"), dict(frame, seed=5))
        self.stage.record(io.BytesIO(b"abc"), frame)
        with self.assertRaisesRegex(ValueError, "conflicting"):
            self.stage.record(io.BytesIO(b"bad"), self.frame(0, b"bad"))
        # Even an identical duplicate header must have its bytes checked.
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            self.stage.record(io.BytesIO(b"bad"), frame)
        with self.assertRaisesRegex(ValueError, "bound"):
            self.stage.record(io.BytesIO(b"four"), self.frame(1, b"four"))
        self.assertEqual((self.stage.directory / "episode-0000.json").read_bytes(), b"abc")
        self.assertFalse((self.stage.directory / "collection.json").exists())
