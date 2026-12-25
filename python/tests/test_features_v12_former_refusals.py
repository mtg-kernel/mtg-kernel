"""FlatV9's former refusals (issue 1606) on synthetic decisions of both seats:
what each row says beyond its frozen action, that nothing else changes, and
what stays refused. The coverage export compares real positions with Rust
(``mtg-kernel/src/flat_v9_former_refusals_tests.rs``)."""
from __future__ import annotations

import copy
import hashlib
import json
import struct
import unittest
from unittest.mock import patch

import torch

from fixtures import actor_observation, public_card
from mtg_kernel_rl import features_v12 as v12
from test_features_v10 import TENSORS, in_game
from test_features_v12 import with_extension


SEATS = ("p0", "p1")
# The explicit action columns of native_flat_tensorizer_v2.rs
# (explicit_action_features_contract_v3), then the hash.
NUMBER, COSTS, CHOICES, HASH = 66, slice(85, 96), slice(96, 99), slice(99, 195)


def decision(seat: int) -> tuple[dict, dict, dict, dict]:
    """An observation of ``seat``'s decision, its engine context, the seat's
    creature and the opponent's."""
    obs = actor_observation(SEATS[seat])
    base = in_game()
    obs.update(schema_version=base["schema_version"], extensions=base["extensions"])
    obs = with_extension(obs)
    battlefield = obs["projection"]["battlefield"]
    return (obs, obs["projection"]["engine_context"], battlefield[seat][0]["stable"],
            battlefield[1 - seat][0]["stable"])


def menu(actor: str, *semantics: dict) -> list[dict]:
    return [{"schema_version": 5, "selected_index": index, "stable_id": f"legal-action-v5:{index}",
             "display_text": None, "semantic": {"actor": actor, **semantic}}
            for index, semantic in enumerate(semantics)]


def encode(obs: dict, actions: list[dict]) -> tuple[v12.EncodedDecision, list[dict]]:
    """The encoded decision and each row's canonical form; the caller's
    observation and menu stay as they are."""
    before = copy.deepcopy((obs, actions))
    with patch.object(v12.frozen_v4, "_digest_features", wraps=v12.frozen_v4._digest_features) as digest:
        encoded = v12.encode_decision(obs, actions)
    assert (obs, actions) == before
    return encoded, [call.args[1] for call in digest.call_args_list if call.args[0] == "legal-action"]


def hash_columns(canonical: dict) -> torch.Tensor:
    """The SHA-512 blocks of action_hash_features_v1, written out again."""
    payload = json.dumps(canonical, sort_keys=True, separators=(",", ":")).encode()
    blocks = b"".join(hashlib.sha512(b"legal-action" + struct.pack("<I", i) + payload).digest() for i in range(6))
    return torch.tensor([n / 0xFFFF_FFFF * 2 - 1 for n in struct.unpack("<96I", blocks)], dtype=torch.float32)


class FormerRefusalTests(unittest.TestCase):
    def assert_same(self, new: v12.EncodedDecision, old: v12.EncodedDecision, *but: str) -> None:
        for name in (*TENSORS, "pairing_node_indices"):
            if name not in but:
                self.assertTrue(torch.equal(getattr(new, name), getattr(old, name)), name)

    def assert_row(self, row: torch.Tensor, ordinary: torch.Tensor, canonical: dict, changes: dict) -> None:
        """``row`` is ``ordinary`` with ``changes`` and ``canonical``'s hash."""
        expected = ordinary.clone()
        for column, value in changes.items():
            expected[column] = value
        expected[HASH] = hash_columns(canonical)
        torch.testing.assert_close(row, expected, rtol=0, atol=0)

    def assert_refused(self, obs: dict, actions: list[dict], message: str) -> None:
        with self.assertRaisesRegex(v12.FeatureSchemaError, message):
            v12.encode_decision(obs, actions)

    def test_the_toxic_keyword_and_oil_counters_are_relaxed(self):
        for seat in (0, 1):
            obs, _, source, _ = decision(seat)
            actions = menu(SEATS[seat], {"action_kind": "pass"})
            plain, _ = encode(obs, actions)
            card = obs["projection"]["battlefield"][seat][0]
            toxic = {"toxic": 1, "hexproof_color_mask": 0, "cant_be_blocked_by_color_mask": 0,
                     "protection_from_werewolves": False}
            card["counters"]["oil"] = 3
            card["characteristics"]["legend_rules"] = toxic
            self.assert_same(encode(obs, actions)[0], plain)
            for field, value in (("toxic", 2), ("hexproof_color_mask", 2), ("cant_be_blocked_by_color_mask", 2),
                                 ("protection_from_werewolves", True)):
                card["characteristics"]["legend_rules"] = {**toxic, field: value}
                with self.subTest(seat=seat, field=field):
                    self.assert_refused(obs, actions, "legend_rules")
            del card["characteristics"]["legend_rules"]
            card["counters"]["net"] = 1
            with self.subTest(seat=seat, field="net"):
                self.assert_refused(obs, actions, "net")

    def test_the_chosen_x_is_the_number_of_every_target_row(self):
        for seat, actor in enumerate(SEATS):
            obs, engine, source, victim = decision(seat)
            engine["current_stage"] = "pending_activation"
            pending = engine["pending_activation"] = {
                "source": source, "controller": actor, "ability_index": 2, "chosen_targets": [],
                "cost_discard_paid": None}
            targets = ({"target_kind": "object", "object": victim},
                       {"target_kind": "player", "player": SEATS[1 - seat]})
            finish = {"action_kind": "finish_effect_selection", "source": source, "selected_count": 1}
            # One mandatory target, and the second of up to two.
            one = [{"action_kind": "choose_target", "source": source, "remaining": 1, "target": target}
                   for target in targets]
            up_to_two = [{"action_kind": "choose_effect_target", "source": source, "selected_count": 1,
                          "min_targets": 0, "max_targets": 2, "target": target} for target in targets] + [finish]
            for semantics in (one, up_to_two, [finish]):
                actions = menu(actor, *semantics)
                pending.pop("loyalty_x", None)
                plain, ordinary = encode(obs, actions)
                pending["loyalty_x"] = 0
                zero, canonical = encode(obs, actions)
                self.assert_same(zero, plain)
                self.assertEqual(canonical, ordinary)
                for x in (1, 7, 255):
                    pending["loyalty_x"] = x
                    encoded, canonical = encode(obs, actions)
                    self.assert_same(encoded, plain, "action_features")
                    self.assertEqual(canonical, [{"semantic": {**row["semantic"], "loyalty_x": x}}
                                                 for row in ordinary])
                    for row in range(len(actions)):
                        with self.subTest(seat=seat, x=x, menu=len(actions), row=row):
                            self.assert_row(encoded.action_features[row], plain.action_features[row], canonical[row],
                                            {NUMBER: x / 16})
                for value in (-1, 256, True, "1"):
                    pending["loyalty_x"] = value
                    with self.subTest(seat=seat, menu=len(actions), value=value):
                        self.assert_refused(obs, actions, "loyalty_x must be a u8")
            # The observation loses the X, so a row that would not carry it
            # refuses, even an X of 0. Without an X the same rows encode.
            for other in ({"action_kind": "activate_ability", "source": source, "ability_index": 0},
                          {"action_kind": "finish_target_selection", "source": source, "selected_count": 1},
                          {"action_kind": "pass"}):
                actions = menu(actor, *one, other)
                pending.pop("loyalty_x", None)
                encode(obs, actions)
                for x in (0, 3):
                    pending["loyalty_x"] = x
                    with self.subTest(seat=seat, x=x, other=other["action_kind"]):
                        self.assert_refused(obs, actions, "its own target menu")
            # The number of a stack item's row is its index.
            stack_item = menu(actor, {**one[0], "target": {"target_kind": "stack_item"}})
            with self.assertRaisesRegex(v12.FeatureSchemaError, "its own target menu"):
                v12._row_facts(obs, stack_item, v12._AdmissionV12())

    def test_a_craft_material_has_no_cost_column(self):
        for seat, actor in enumerate(SEATS):
            obs, engine, source, victim = decision(seat)
            graveyard = obs["projection"]["graveyards"][seat][0]["stable"]
            permanent = obs["projection"]["battlefield"][seat][1]["stable"]
            engine["current_stage"] = "pending_activation"
            engine["pending_activation"] = {"source": source, "controller": actor, "ability_index": 0,
                                            "chosen_targets": [], "cost_discard_paid": None}

            def costs(kind: str, *candidates: dict) -> list[dict]:
                return menu(actor, *({"action_kind": "choose_cost_target", "source": source, "candidate": candidate,
                                      "cost_kind": kind, "remaining": 1} for candidate in candidates))

            plain, ordinary = encode(obs, costs("SacrificePermanents", permanent, graveyard))
            encoded, canonical = encode(obs, costs("ExileCraftMaterial", permanent, graveyard))
            self.assert_same(encoded, plain, "action_features")
            for row in range(2):
                with self.subTest(seat=seat, row=row):
                    self.assertEqual(canonical[row], {"semantic": {**ordinary[row]["semantic"],
                                                                   "cost_kind": "ExileCraftMaterial"}})
                    self.assert_row(encoded.action_features[row], plain.action_features[row], canonical[row],
                                    {COSTS: 0.0})
            hand = obs["own_hand"][0]["stable"]
            theirs = obs["projection"]["graveyards"][1 - seat][0]["stable"]
            for candidate in (hand, victim, theirs):
                with self.subTest(seat=seat, candidate=candidate):
                    self.assert_refused(obs, costs("ExileCraftMaterial", candidate), "craft material")
            for change in ({"remaining": 0}, {"remaining": 256}, {"extra": None}):
                actions = costs("ExileCraftMaterial", permanent)
                actions[0]["semantic"].update(change)
                with self.subTest(seat=seat, change=change):
                    self.assert_refused(obs, actions, "ExileCraftMaterial cost requires")

    def test_returning_a_permanent_has_no_choice_column(self):
        for seat, actor in enumerate(SEATS):
            obs, engine, source, _ = decision(seat)
            engine["current_stage"] = "pending_optional_cost"
            pending = engine["pending_optional_cost"] = {
                "player": actor, "source": source, "discard_cards": 0, "sacrifice_lands": 0, "discard_payable": False,
                "sacrifice_payable": False, "spell_resume_source": None, "spell_resume_zone": None}

            def choices(*names: str) -> list[dict]:
                return menu(actor, *({"action_kind": "choose_optional_cost_which", "choice": name} for name in names))

            actions = choices("Decline", "ReturnPermanent")
            encoded, canonical = encode(obs, actions)
            decline, taken = encoded.action_features
            self.assertEqual(canonical, [{"semantic": {"action_kind": "choose_optional_cost_which", "actor": "self",
                                                       "choice": name}} for name in ("Decline", "ReturnPermanent")])
            self.assertEqual(decline[CHOICES].tolist(), [1, 0, 0])
            self.assert_row(decline, decline, canonical[0], {})
            self.assert_row(taken, decline, canonical[1], {CHOICES: 0.0})
            self.assertEqual(encoded.action_ref_action_indices.tolist(), [])
            for names in (("ReturnPermanent",), ("ReturnPermanent", "Decline"), ("Discard", "ReturnPermanent"),
                          ("Decline", "ReturnPermanent", "ReturnPermanent"), ("Decline", "Discard")):
                with self.subTest(seat=seat, names=names):
                    self.assert_refused(obs, choices(*names), "")
            spell = obs["projection"]["stack"][0]["source"]
            for change in ({"discard_cards": 1}, {"sacrifice_lands": 1}, {"discard_payable": True},
                           {"sacrifice_payable": True}, {"spell_resume_source": spell},
                           {"spell_resume_zone": "Graveyard"}):
                with self.subTest(seat=seat, change=change):
                    changed = copy.deepcopy(obs)
                    changed["projection"]["engine_context"]["pending_optional_cost"].update(change)
                    self.assert_refused(changed, actions, "stands alone")
            pending["player"] = SEATS[1 - seat]
            self.assert_refused(obs, actions, "pending_optional_cost")
            engine.update(current_stage="priority", pending_optional_cost=None)
            self.assert_refused(obs, actions, "requires its pending_optional_cost")

    def creature_choice(self, seat: int, options: list) -> tuple[dict, dict, dict, list[dict]]:
        """The seat's creature asks ``options``."""
        actor = SEATS[seat]
        obs, engine, source, _ = decision(seat)
        engine["current_stage"] = "pending_effect"
        choice = {"choice_kind": "options", "player": actor, "structural_path": [0], "option_count": len(options)}
        engine["pending_effect"] = {"source": source, "controller": actor, "choice": choice}
        obs["extensions"]["historical_public_sources"] = [
            {"context": {"kind": "pending_effect"}, "source": source, "stack_item_kind": "triggered_ability"}]
        actions = menu(actor, *({"action_kind": "choose_effect_option", "source": source, "option_index": index,
                                 "option_count": len(options)} for index in range(len(options))))
        return obs, choice, source, actions

    def test_a_creature_choice_s_answer_is_its_number(self):
        menus = (
            (["Decline", {"PayGreen": 1}, {"PayGreen": 3}], [0, 1, 3]),
            (["Decline", "PayWhiteBlackAndTwoLife"], [0, 1]),
            (["Decline", *({"RemoveCounter": kind} for kind in v12.COUNTER_KINDS)], list(range(13))),
        )
        for seat in (0, 1):
            for options, answers in menus:
                obs, choice, _, actions = self.creature_choice(seat, options)
                plain, ordinary = encode(obs, actions)
                choice["creature_options"] = options
                encoded, canonical = encode(obs, actions)
                self.assert_same(encoded, plain, "action_features")
                for row, answer in enumerate(answers):
                    with self.subTest(seat=seat, option=options[row]):
                        said = {"answer": answer} if answer else {}
                        self.assertEqual(canonical[row], {"semantic": {**ordinary[row]["semantic"], **said}})
                        self.assert_row(encoded.action_features[row], plain.action_features[row], canonical[row],
                                        {NUMBER: answer / 16})

    def test_a_creature_choice_must_say_what_every_option_does(self):
        for options in (["Decline"], ["Decline", "Decline", "Decline"], {"Decline": 0}, [None, "Decline"],
                        ["Decline", "PayGreen"], ["Decline", {"PayGreen": 0}], ["Decline", {"PayGreen": True}],
                        ["Decline", {"PayGreen": 256}], ["Decline", {"RemoveCounter": "Flying"}],
                        ["Decline", {"RemoveCounter": {"NamedV1": "Flying"}}],
                        ["Decline", {"PayGreen": 1, "RemoveCounter": "Oil"}],
                        ["Decline", {"CopyExiledCreature": {"card_def": 40}}]):
            obs, choice, _, actions = self.creature_choice(0, ["Decline", "Decline"])
            choice["creature_options"] = options
            with self.subTest(options=options):
                self.assert_refused(obs, actions, "creature")

    def test_an_option_to_copy_names_the_card_its_source_exiled(self):
        """Two exiled cards share a name, a third one has another source."""
        for seat in (0, 1):
            wanted = [41, 42, 41]
            obs, choice, source, actions = self.creature_choice(
                seat, [{"CopyExiledCreature": {"card_def": card}} for card in wanted])
            projection = obs["projection"]
            exile = [public_card(200 + index, card, SEATS[index % 2], "Exile")
                     for index, card in enumerate([41, 40, 42, 41, 41])]
            projection["exile"] += exile
            other = projection["battlefield"][1 - seat][0]["stable"]
            projection["object_relations"] = [
                {"relation_kind": "exiled_by", "object": exile[index]["stable"],
                 "exiled_by": other if index == 3 else source} for index in (4, 3, 2, 1, 0)]
            obs = with_extension(obs)
            choice = obs["projection"]["engine_context"]["pending_effect"]["choice"]
            plain, ordinary = encode(obs, actions)
            choice["creature_options"] = [{"CopyExiledCreature": {"card_def": card}} for card in wanted]
            encoded, canonical = encode(obs, actions)
            self.assert_same(encoded, plain, "action_features", "action_ref_features", "action_ref_card_ids",
                             "action_ref_action_indices", "action_ref_node_indices")
            copied = [exile[index]["stable"] for index in (0, 2, 4)]
            objects = encoded.object_card_ids.tolist()
            nodes = encoded.action_ref_node_indices.tolist()
            self.assertEqual(encoded.action_ref_action_indices.tolist(), [0, 0, 1, 1, 2, 2])
            self.assertEqual(encoded.action_ref_card_ids.tolist()[1::2], [card + 1 for card in wanted])
            self.assertEqual([objects[node] for node in nodes[1::2]], [card + 1 for card in wanted])
            self.assertEqual(len(set(nodes[1::2])), 3, "each option names a card of its own")
            self.assertEqual(nodes[0::2], plain.action_ref_node_indices.tolist())
            for row, ref in enumerate(copied):
                with self.subTest(seat=seat, row=row):
                    self.assertEqual(canonical[row], {"semantic": {
                        **ordinary[row]["semantic"],
                        "copy_of": {"card_db_id": ref["card_db_id"], "zone": "Exile",
                                    "owner": "self" if ref["owner"] == SEATS[seat] else "opponent",
                                    "controller": "self" if ref["controller"] == SEATS[seat] else "opponent"}}})
                    self.assert_row(encoded.action_features[row], plain.action_features[row], canonical[row], {})
            for cards in ([41, 41, 42], [41, 42, 40], [40, 41, 42], [41, 42, 43]):
                choice["creature_options"] = [{"CopyExiledCreature": {"card_def": card}} for card in cards]
                with self.subTest(seat=seat, cards=cards):
                    self.assert_refused(obs, actions, "copy an exiled creature")


if __name__ == "__main__":
    unittest.main()
