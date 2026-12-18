"""Synthetic release fixture. Tests need no model download, torch or engine."""

import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import paper_ppo_bindings_v1 as pins


def release():
    p = b"synthetic parameters"
    features = dict(feature_encoding_digest="encoding", feature_contract_digest="contract")
    source = dict(features_source_sha256="source", feature_descriptor_sha256="descriptor")
    m = dict(target=dict(**features, **source, card_db_hash=pins.RELEASE_DB,
                         registry=dict(sha256=pins.CARDS_SHA), registry_card_count=192),
             payload=dict(bytes=len(p), sha256=pins.digest(p)))
    initial = (pins.canonical(m) + "\n").encode()
    origin = dict(**features, **source, destination_card_db_hash=pins.RELEASE_DB,
                  destination_registry_sha256=pins.CARDS_SHA, destination_card_count=192,
                  initial_weights_sha256=pins.digest(p), initialization_manifest_sha256=pins.digest(initial))
    state = dict(**features, card_db_hash=pins.RELEASE_DB, source_import=origin, state_sha256="state",
                 adam_step=13, parameters=[0, 1, 4294967295], first_moments=[9], second_moments=[11])
    return initial, p, json.dumps(state, separators=(",", ":")).encode()


class RebindingTests(unittest.TestCase):
    def test_only_three_checkpoint_fields_change(self):
        initial, params, state = release()
        actual = pins.derive(initial, params, state)
        expected_init = initial.replace(pins.RELEASE_DB.encode(), pins.TARGET_DB.encode())
        expected = state.replace(pins.RELEASE_DB.encode(), pins.TARGET_DB.encode()).replace(
            pins.digest(initial).encode(), pins.digest(expected_init).encode())
        self.assertEqual(actual["checkpoint_sha256"], pins.digest(expected))
        self.assertEqual(actual["initialization_sha256"], pins.digest(expected_init))
        self.assertEqual((actual["stored_state_sha256"], actual["adam_step"]), ("state", 13))

    def test_registry_features_and_provenance(self):
        initial, params, state = release()
        for old in (pins.RELEASE_DB, pins.CARDS_SHA, pins.digest(initial), "encoding", "descriptor"):
            with self.subTest(old=old), self.assertRaises(ValueError):
                pins.derive(initial, params, state.replace(json.dumps(old).encode(), b'"other"', 1))
        with self.assertRaisesRegex(ValueError, "parameters"):
            pins.derive(initial, params + b"x", state)

    def test_reject_reformatting_or_an_unexpected_fourth_substitution(self):
        initial, params, state = release()
        for changed in (state + b"\n", state.replace(b'"state"', json.dumps(pins.RELEASE_DB).encode())):
            with self.assertRaises(ValueError):
                pins.derive(initial, params, changed)
        with self.assertRaisesRegex(ValueError, "non-binding"):
            pins.identical_elsewhere(b"abc:13", b"def:14", [("abc", "def", 1)])

    def test_check_source_and_output_before_accepting(self):
        initial, params, state = release()
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            init = path / "init-generated-b"
            init.mkdir()
            (init / "initialization.json").write_bytes(initial)
            (init / "parameters.f32le").write_bytes(params)
            file = path / (pins.digest(state) + ".json")
            file.write_bytes(state)
            with self.assertRaisesRegex(ValueError, "release differs"):
                pins.verify("g115", path)
            result = pins.derive(initial, params, state)
            with patch.multiple(pins, INITIAL=pins.digest(initial), PARAMETERS=pins.digest(params),
                                PRIOR_INPUTS={"g115": pins.digest(state)},
                                TARGET_INITIAL=result["initialization_sha256"]):
                with self.assertRaisesRegex(ValueError, "reconstruction differs"):
                    pins.verify("g115", path)
                with patch.dict(pins.REBOUND, g115=result["checkpoint_sha256"]):
                    self.assertEqual(pins.verify("g115", path), result)
                    file.write_bytes(state.replace(b'"adam_step":13', b'"adam_step":12'))
                    with self.assertRaisesRegex(ValueError, "release differs"):
                        pins.verify("g115", path)


if __name__ == "__main__":
    unittest.main()
