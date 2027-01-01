"""Synthetic CubeV1 mana menus against the native FlatV9 row layout."""
from __future__ import annotations

import copy
import hashlib
import json
import struct
import unittest
from unittest.mock import patch

import torch

from fixtures import actor_observation, legal_actions
from mtg_kernel_rl import features_v11 as v11
from mtg_kernel_rl import features_v12 as v12
from test_features_v10 import in_game
from test_features_v12 import with_extension


ORDINARY = "activate_mana_ability"
LAND_TYPE = "activate_land_type_mana_v1"
REPLACED = "activate_replaced_mana_ability_v1"


def decision(seat: int = 0) -> tuple[dict, dict]:
    actor = ("p0", "p1")[seat]
    obs = actor_observation(actor)
    base = in_game()
    obs.update(schema_version=base["schema_version"], extensions=base["extensions"])
    battlefield = obs["projection"]["battlefield"][seat]
    source = battlefield[1]["stable"]
    # P1 controls P0's land. Keep its older incarnation resolvable as a paid
    # cost so a registry lookup alone cannot establish a live source.
    source.update(owner="p0", zone_change_count=1)
    obs["projection"]["stack"][0]["paid_cost_refs"] = [{**source, "zone_change_count": 0}]
    if seat == 1:
        # A matching card token alone would pick the wrong copy.
        other = copy.deepcopy(battlefield[1])
        other["stable"]["arena_id"] = 15
        battlefield.insert(1, other)
    return with_extension(obs), source


def menu(source: dict, choices: list[tuple[str, str | None]]) -> list[dict]:
    actor = source["controller"]
    actions = legal_actions(actor)[:1]
    for index, (kind, color) in enumerate(choices, 1):
        actions.append({"schema_version": 5, "selected_index": index, "stable_id": f"legal-action-v5:{index}",
                        "display_text": None if actor == "p1" else f"Tap for {color}",
                        "semantic": {"action_kind": kind, "actor": actor, "source": source, "mana_choice": color}})
    return actions


def native_row(seat: int, kind: str, color: str) -> tuple[dict, torch.Tensor]:
    """Independent layout and SHA-512 blocks from native_flat_tensorizer_v2.rs
    (explicit_action_features_contract_v3 and action_hash_features_v1)."""
    source = {"card_db_id": 10 + seat, "owner": ("self", "opponent")[seat],
              "controller": "self", "zone": "Battlefield"}
    canonical = {"semantic": {"action_kind": kind, "actor": "self", "source": source, "mana_choice": color}}
    payload = json.dumps(canonical, sort_keys=True, separators=(",", ":")).encode()
    blocks = b"".join(hashlib.sha512(b"legal-action" + struct.pack("<I", i) + payload).digest() for i in range(6))
    row = torch.zeros(196, dtype=torch.float32)
    # Mana kind, actor, source owner/controller/zone, absent target, mana,
    # default cast mode, cost and optional cost choice. Include stays zero.
    row[[3, 27, 30 + seat, 33, 38, 47, 70, 71 + "WUBRG".index(color), 83, 85, 96]] = 1
    row[66] = (1 if kind == LAND_TYPE else 0) / 16
    row[99:195] = torch.tensor([n / 0xFFFF_FFFF * 2 - 1 for n in struct.unpack("<96I", blocks)], dtype=torch.float32)
    return canonical, row


class LandTypeManaTests(unittest.TestCase):
    def test_same_source_and_color_have_distinct_ordered_rows_on_both_seats(self):
        for seat in (0, 1):
            with self.subTest(seat=seat):
                obs, source = decision(seat)
                choices = [(kind, color) for color in "GBWRU" for kind in (ORDINARY, LAND_TYPE)]
                actions = menu(source, choices)
                original = copy.deepcopy((obs, actions))
                with patch.object(v12.frozen_v4, "_digest_features", wraps=v12.frozen_v4._digest_features) as digest:
                    encoded = v12.encode_decision(obs, actions)
                self.assertEqual((obs, actions), original)
                canonical = [call.args[1] for call in digest.call_args_list if call.args[0] == "legal-action"]
                expected = [native_row(seat, kind, color) for kind, color in choices]
                self.assertEqual(canonical[1:], [value for value, _ in expected])
                torch.testing.assert_close(encoded.action_features[1:], torch.stack([row for _, row in expected]),
                                           rtol=0, atol=0)
                self.assertEqual(encoded.action_ref_action_indices.tolist(), list(range(1, 11)))
                # Two hand cards, a creature and, for P1, the other copy.
                self.assertEqual(encoded.action_ref_node_indices.tolist(), [3 + seat] * 10)
                self.assertEqual(encoded.action_ref_card_ids.tolist(), [11 + seat] * 10)
                refs = torch.zeros((10, 25), dtype=torch.float32)
                refs[:, [0, 10 + seat, 13, 18]] = 1  # Source, owner, controller, Battlefield
                torch.testing.assert_close(encoded.action_ref_features, refs, rtol=0, atol=0)

    def test_ordinary_taps_keep_flat_v8_rows_and_flat_v8_refuses_the_new_kind(self):
        obs, source = decision()
        relaxed = v12.sanitize_observation(v12.split_extension(obs)[0])
        actions = menu(source, [(ORDINARY, color) for color in (*"WUBRGC", None)])
        old = v11.encode_decision(relaxed, actions)
        new = v12.encode_decision(obs, actions)
        for field in ("action_features", "action_ref_features", "action_ref_card_ids",
                      "action_ref_node_indices", "action_ref_action_indices"):
            self.assertTrue(torch.equal(getattr(new, field), getattr(old, field)), field)
        with self.assertRaisesRegex(v11.FeatureSchemaError, LAND_TYPE):
            v11.encode_decision(relaxed, menu(source, [(ORDINARY, "G"), (LAND_TYPE, "G")]))

    def test_replacement_taps_refuse_the_whole_menu_by_name(self):
        for seat in (0, 1):
            obs, source = decision(seat)
            actions = menu(source, [(ORDINARY, None), (ORDINARY, "B")])
            victim = obs["projection"]["battlefield"][seat][0]["stable"]
            for ability, target in (("Printed", None), ("Printed", victim), ("Restricted", None)):
                actions[-1]["semantic"] = {"action_kind": REPLACED, "actor": obs["acting_player"], "source": source,
                                           "ability": {ability: "B"}, "cost_target": target}
                with self.subTest(seat=seat, ability=ability, target=target), self.assertRaisesRegex(
                        v12.FeatureSchemaError, REPLACED):
                    v12.encode_decision(obs, actions)

    def test_invalid_taps_refuse_the_whole_menu(self):
        obs, source = decision()
        actions = menu(source, [(ORDINARY, "B"), (LAND_TYPE, "B")])
        valid = actions[-1]["semantic"]
        victim = obs["projection"]["battlefield"][0][0]["stable"]
        invalid = [
            *({k: v for k, v in valid.items() if k != missing} for missing in valid),
            *({**valid, "mana_choice": color} for color in ("C", None, "", "WU", "b", 3, True, ["B"])),
            *({**valid, "actor": actor} for actor in ("p1", "self", None)),
            *({**valid, "source": ref} for ref in (
                None, [source], {}, {**source, "extra": 0}, {**source, "arena_id": 999},
                {**source, "zone_change_count": True}, {**source, "zone_change_count": 0},
                {**source, "card_db_id": 11}, {**source, "owner": "p1"},
                obs["projection"]["battlefield"][1][1]["stable"], obs["own_hand"][0]["stable"])),
            {**valid, "number": 1}, {**valid, "cost_target": None}, {**valid, "cost_target": victim},
            {**valid, "action_kind": ORDINARY, "number": 1},
            {**valid, "action_kind": ORDINARY, "cost_target": victim},
            {**valid, "action_kind": REPLACED},
        ]
        for semantic in invalid:
            with self.subTest(semantic=semantic), self.assertRaises(v12.FeatureSchemaError):
                v12.encode_decision(obs, [*actions[:-1], {**actions[-1], "semantic": semantic}])
        for change in ({"selected_index": 1}, {"stable_id": actions[1]["stable_id"]}, {"extra": None}):
            with self.subTest(change=change), self.assertRaises(v12.FeatureSchemaError):
                v12.encode_decision(obs, [*actions[:-1], {**actions[-1], **change}])

    def test_paid_cost_cannot_authorize_a_stale_land_type_tap(self):
        for seat in (0, 1):
            obs, source = decision(seat)
            stale, = obs["projection"]["stack"][0]["paid_cost_refs"]
            self.assertEqual(stale, {**source, "zone_change_count": 0})
            actions = menu(source, [(ORDINARY, "B"), (LAND_TYPE, "B")])
            v12.encode_decision(obs, actions)
            actions[-1]["semantic"]["source"] = stale
            with self.subTest(seat=seat), self.assertRaisesRegex(
                v12.FeatureSchemaError, "must match a live battlefield card"
            ):
                v12.encode_decision(obs, actions)
