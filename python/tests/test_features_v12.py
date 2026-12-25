"""FlatV9 (features_v12.py): the Cube feature contract on FlatV8.

Every FlatV9 tensor is the FlatV8 tensor of the relaxed observation, with the
FlatV9 object and state columns appended; each column reads its own public
field; the relaxation clears exactly the fields the columns encode; and the
descriptor and the Rust identity match the actual source.
"""
from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path
import unittest

import torch

from mtg_kernel_rl import features_v11 as v11
from mtg_kernel_rl import features_v12 as v12
from fixtures import legal_actions, stable_ref
from test_features_v10 import TENSORS, in_game


ROOT = Path(__file__).resolve().parents[2]
O = v12.PREDECESSOR_OBJECT_FEATURE_DIM
S = v12.PREDECESSOR_STATE_FEATURE_DIM


def public_cards(obs: dict) -> list[dict]:
    p = obs["projection"]
    return [*p["battlefield"][0], *p["battlefield"][1], *p["graveyards"][0], *p["graveyards"][1], *p["exile"]]


PLAIN_HISTORY = {"turn_sequence": 0, "turns_begun": [0, 0], "consecutive_turn": False,
                 "attacked": [False, False], "creature_died": False, "lost_life": [False, False],
                 "tutor": [{"status": "none", "depth": 0, "draws_since": 0}] * 2}


def with_extension(obs: dict, facts: dict[int, dict] | None = None, attacked: int = 0,
                   history: dict | None = None) -> dict:
    """The observation with an extension of default facts, overridden by
    arena id from ``facts``."""
    obs = copy.deepcopy(obs)
    cards = []
    for card in public_cards(obs):
        zone = card["stable"]["zone"]
        entry = {"stable": copy.deepcopy(card["stable"]), "keywords": 0, "planeswalker": False, "loyalty": 0,
                 "entered_turns_ago": 3 if zone == "Battlefield" else None,
                 "plotted_turns_ago": 0 if zone == "Exile" and card.get("plotted_turn") is not None else None}
        entry.update((facts or {}).get(card["stable"]["arena_id"], {}))
        cards.append(entry)
    obs["extensions"]["flat_v9"] = {"cards": cards, "creatures_attacked_this_turn": attacked,
                                    "history": copy.deepcopy(history or PLAIN_HISTORY)}
    return obs


def encode(obs: dict) -> v12.EncodedDecision:
    return v12.encode_decision(copy.deepcopy(obs), legal_actions())


def node_of(obs: dict, arena_id: int) -> int:
    base = v11._base_observation(v12.sanitize_observation(v12.split_extension(obs)[0]))
    registry = v12.frozen_v4._objects(base)[0]
    card = next(card for card in public_cards(obs) if card["stable"]["arena_id"] == arena_id)
    return registry.resolve(card["stable"])


class FeaturesV12Tests(unittest.TestCase):
    def setUp(self) -> None:
        self.obs = in_game()
        self.assertTrue(public_cards(self.obs), "the fixture needs public cards")
        self.card = public_cards(self.obs)[0]
        self.arena = self.card["stable"]["arena_id"]

    def assert_v8_plus_columns(self, obs: dict, new: v12.EncodedDecision) -> None:
        old = v11.encode_decision(v12.sanitize_observation(v12.split_extension(obs)[0]), legal_actions())
        for name in TENSORS:
            if name in ("state", "object_features"):
                continue
            self.assertTrue(torch.equal(getattr(old, name), getattr(new, name)), name)
        self.assertTrue(torch.equal(new.object_features[:, :O], old.object_features))
        self.assertTrue(torch.equal(new.state[:S], old.state))
        self.assertTrue(torch.equal(new.pairing_node_indices, old.pairing_node_indices))

    def test_plain_observation_is_v8_with_zero_columns(self):
        obs = with_extension(self.obs)
        new = encode(obs)
        self.assert_v8_plus_columns(obs, new)
        self.assertEqual(tuple(new.object_features.shape[1:]), (v12.OBJECT_FEATURE_DIM,))
        self.assertEqual(new.state.shape[0], v12.STATE_FEATURE_DIM)
        # The fixture's one exile permission, held by the actor.
        permission = obs["projection"]["exile_play_permissions"][0]
        self.assertEqual(permission["holder"], obs["acting_player"])
        expected = torch.zeros((new.object_features.shape[0], 25))
        expected[node_of(obs, permission["object"]["arena_id"]), 10] = 1.0
        self.assertTrue(torch.equal(new.object_features[:, O:O + 25], expected))
        # Only the tutor markers' "none" columns are set in a plain history.
        nonzero = [i for i, x in enumerate(new.state[S:].tolist()) if x != 0.0]
        self.assertEqual(nonzero, [37, 44])
        self.assertEqual(new.schema.object_feature_dim, 131)
        self.assertEqual(new.schema.state_dim, 290)
        self.assertEqual(new.schema.contract_digest, v12.feature_contract_fingerprint())
        self.assertEqual(new.schema.encoding_digest, v12.encoding_contract_fingerprint())

    def test_engine_priority_version_is_transport_metadata(self):
        obs = with_extension(self.obs)
        baseline = encode(obs)
        surface = obs["projection"]["surface_context"]
        surface["engine_priority_version"] = 1
        current = encode(obs)
        for name in (*TENSORS, "pairing_node_indices"):
            self.assertTrue(torch.equal(getattr(current, name), getattr(baseline, name)), name)
        self.assertEqual(surface["engine_priority_version"], 1)
        for invalid in (None, True, 0, 2, 1.0):
            with self.subTest(version=invalid):
                surface["engine_priority_version"] = invalid
                with self.assertRaisesRegex(v12.FeatureSchemaError, "engine_priority_version"):
                    encode(obs)

    def test_granted_actions_keep_the_source_and_pairing_and_add_the_donor(self):
        obs = with_extension(self.obs)
        host = obs["projection"]["battlefield"][0][0]["stable"]
        donor = obs["projection"]["exile"][0]["stable"]
        actions = legal_actions()[:1]
        for index in range(1, 3):
            actions.append({"schema_version": 5, "selected_index": index, "stable_id": f"legal-action-v5:{index}",
                            "display_text": None, "semantic": {"action_kind": "activate_ability", "actor": "p0", "source": host,
                                         "ability_index": index, "granted_ability": [donor, index - 1]}})
        original = copy.deepcopy(actions)
        plain = copy.deepcopy(actions)
        for action in plain[1:]:
            del action["semantic"]["granted_ability"]
        raw, _ = v12.split_extension(obs)
        old = v11.encode_decision(v12.sanitize_observation(raw), plain)
        new = v12.encode_decision(obs, actions)
        self.assertEqual(actions, original)
        self.assertTrue(torch.equal(new.pairing_node_indices, old.pairing_node_indices))
        self.assertEqual(new.action_ref_action_indices.tolist(), [1, 1, 2, 2])
        self.assertEqual(new.action_ref_node_indices.tolist(),
                         [node_of(obs, host["arena_id"]), node_of(obs, donor["arena_id"])] * 2)
        self.assertEqual(new.action_features[1:, 66].tolist(), [0.0, 1.0 / 16])
        self.assertFalse(torch.equal(new.action_features[1], old.action_features[1]))
        for invalid in (False, 65536, -1):
            actions[1]["semantic"]["granted_ability"] = [donor, invalid]
            with self.assertRaisesRegex(v12.FeatureSchemaError, "u16 ordinal"):
                v12.encode_decision(obs, actions)

    def test_granted_context_records_are_verified_before_relaxation(self):
        obs = with_extension(self.obs)
        p = obs["projection"]
        host = p["battlefield"][0][0]["stable"]
        donor = p["exile"][0]["stable"]
        p["engine_context"]["pending_activation"] = {"source": host, "granted_ability": [donor, 0]}
        expected = {"stack_index": None, "host": host, "donor": donor, "printed_ability_ordinal": 0}
        ext = obs["extensions"]["flat_v9"]
        with self.assertRaisesRegex(v12.FeatureSchemaError, "differ from the public context"):
            v12.split_extension(obs)
        ext["granted_abilities_v1"] = [expected]
        raw, ext = v12.split_extension(obs)
        _, state = v12.columns(raw, ext)
        self.assertEqual(state[53:55], [1.0, 0.0])
        self.assertTrue(any(state[55:]))
        relaxed = v12.sanitize_observation(raw)
        self.assertNotIn("granted_ability", relaxed["projection"]["engine_context"]["pending_activation"])
        self.assertEqual(raw["projection"]["engine_context"]["pending_activation"]["granted_ability"], [donor, 0])
        expected["printed_ability_ordinal"] = False
        with self.assertRaisesRegex(v12.FeatureSchemaError, "differ from the public context"):
            v12.split_extension(obs)

    def test_ninja_emblem_counts_are_actor_relative_and_unclamped(self):
        for actor, expected in (("p0", [0.1, 2.3]), ("p1", [2.3, 0.1])):
            obs = with_extension(self.obs)
            obs["acting_player"] = actor
            for emblems in (None, [0, 0], [1, 23]):
                with self.subTest(actor=actor, emblems=emblems):
                    obs["projection"]["ninja_emblems"] = emblems
                    raw, extension = v12.split_extension(obs)
                    _, state = v12.columns(raw, extension)
                    want = expected if emblems == [1, 23] else [0.0, 0.0]
                    torch.testing.assert_close(torch.tensor(state[51:53]), torch.tensor(want),
                                               atol=0, rtol=0)
                    self.assertNotIn("ninja_emblems", v12.sanitize_observation(raw)["projection"])
                    self.assertEqual(raw["projection"]["ninja_emblems"], emblems)
        for malformed in ([0], [0, 0, 0], [0, True], [-1, 0], [0, 65536], [0, 1.0], {"p0": 0, "p1": 0}):
            with self.subTest(emblems=malformed):
                obs = with_extension(self.obs)
                obs["projection"]["ninja_emblems"] = malformed
                with self.assertRaisesRegex(v12.FeatureSchemaError, "two u16 counts"):
                    encode(obs)

    def test_the_extension_is_required_and_exact(self):
        with self.assertRaises(v12.FeatureSchemaError):
            encode(self.obs)
        obs = with_extension(self.obs)
        obs["extensions"]["flat_v9"]["cards"].pop()
        with self.assertRaises(v12.FeatureSchemaError):
            encode(obs)
        obs = with_extension(self.obs)
        obs["extensions"]["flat_v9"]["cards"][0]["stable"]["zone_change_count"] += 1
        with self.assertRaises(v12.FeatureSchemaError):
            encode(obs)
        obs = with_extension(self.obs)
        obs["extensions"]["flat_v9"]["extra"] = 1
        with self.assertRaises(v12.FeatureSchemaError):
            encode(obs)

    def test_planeswalker_loyalty_and_keywords_read_the_extension(self):
        obs = with_extension(self.obs, {self.arena: {"planeswalker": True, "loyalty": 4, "keywords": 0b1010001}})
        new = encode(obs)
        self.assert_v8_plus_columns(obs, new)
        row = new.object_features[node_of(obs, self.arena), O:].tolist()
        self.assertEqual(row[0], 1.0)
        self.assertAlmostEqual(row[1], 0.4, places=6)
        self.assertEqual(row[3:10], [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0])
        # A planeswalker's loyalty changes the tensor.
        other = encode(with_extension(self.obs, {self.arena: {"planeswalker": True, "loyalty": 3}}))
        self.assertFalse(torch.equal(other.object_features, new.object_features))

    def test_charge_counters_are_relaxed_and_encoded(self):
        obs = with_extension(self.obs)
        self.card_in(obs)["counters"]["charge"] = 3
        with self.assertRaises(v12.FeatureSchemaError):
            v11.encode_decision(v12.split_extension(obs)[0], legal_actions())
        new = encode(obs)
        self.assert_v8_plus_columns(obs, new)
        self.assertAlmostEqual(new.object_features[node_of(obs, self.arena), O + 2].item(), 0.3, places=6)
        # The relaxed observation is the plain one.
        plain = encode(with_extension(self.obs))
        self.assertTrue(torch.equal(new.object_features[:, :O], plain.object_features[:, :O]))

    def test_effective_identity_and_creature_upgrade(self):
        obs = with_extension(self.obs)
        card = self.card_in(obs)
        card["characteristics"]["effective_identity"] = {"names": ["A", "B"], "mana_value": 5,
                                                         "supertypes": ["Legendary"]}
        card["creature_upgrade"] = {"finality": 1, "temporary_creature": [2, 2, 7], "suppressed_by": [],
                                    "graveyard_adventure": None, "haste_blockers_only": True,
                                    "creature_types": None, "base_stats": None, "color": None,
                                    "keyword_grants": [[1, 3]], "keyword_losses": [], "combat_impulse": 9,
                                    "once_activated": [], "wurmlet_resolved_turn": None}
        new = encode(obs)
        self.assert_v8_plus_columns(obs, new)
        row = new.object_features[node_of(obs, self.arena), O:].tolist()
        self.assertEqual(row[14], 1.0)
        self.assertAlmostEqual(row[15], 0.5, places=6)
        self.assertEqual((row[16], row[17]), (1.0, 0.5))
        self.assertEqual(row[18], 1.0)
        self.assertAlmostEqual(row[19], 0.1, places=6)
        self.assertEqual((row[20], row[21], row[22], row[23], row[24]), (1.0, 0.125, 0.0, 1.0, 1.0))

    def test_exile_permissions(self):
        obs = copy.deepcopy(self.obs)
        p = obs["projection"]
        exiled = copy.deepcopy(p["battlefield"][0][0])
        exiled["stable"]["arena_id"] = 999
        exiled["stable"]["zone"] = "Exile"
        p["exile"].append(exiled)
        p["exile_play_permissions"].append({
            "without_mana_cost": True, "object": copy.deepcopy(exiled["stable"]), "holder": "p1",
            "play_or_cast": "cast", "zone_change_generation": 0,
            "expiry": {"expiry_kind": "until_holders_next_end_step"}})
        obs = with_extension(obs)
        relaxed = v12.sanitize_observation(v12.split_extension(obs)[0])
        permission = relaxed["projection"]["exile_play_permissions"][-1]
        self.assertNotIn("without_mana_cost", permission)
        self.assertEqual(permission["expiry"], {"expiry_kind": "end_of_turn"})
        new = encode(obs)
        self.assert_v8_plus_columns(obs, new)
        row = new.object_features[node_of(obs, 999), O:].tolist()
        self.assertEqual(row[10:14], [0.0, 1.0, 1.0, 1.0])

    def test_state_columns(self):
        obs = copy.deepcopy(self.obs)
        p = obs["projection"]
        p["restricted_mana"] = [[{"color": "C", "restriction": "ArtifactSpellV1", "source_card_def": 1,
                                  "source": None}],
                                [{"color": "G", "restriction": {"ChosenCreatureTypeV60": None},
                                  "source_card_def": 2, "source": None},
                                 {"color": "G", "restriction": "CreatureSpell", "source_card_def": 2,
                                  "source": None}]]
        p["poison_counters"] = [2, 5]
        p["public_shroud"] = {"permanents": [], "players": [False, True]}
        p["turn_schedule"] = {"occurrence": 4, "legacy_round": 2, "own_turns_started": [3, 1],
                              "previous_player": "p0", "next_regular_player": "p1",
                              "current_extra": {"creation_ordinal": 1, "captured_controller": "p0",
                                                "physical_owner": "p0", "spell_copy": False},
                              "queued_next_first": [{"creation_ordinal": 2, "captured_controller": "p1",
                                                     "physical_owner": "p1", "spell_copy": False}]}
        obs = with_extension(obs, attacked=3)
        state = encode(obs).state[S:].tolist()
        actor_is_p0 = obs["acting_player"] == "p0"
        mine, theirs = (0, 1) if actor_is_p0 else (1, 0)
        colorless = [0.0] * 5 + [0.1]
        green = [0.0, 0.0, 0.0, 0.0, 0.2, 0.0]
        self.assertEqual([round(x, 6) for x in state[0:12]], (colorless + green) if actor_is_p0 else (green + colorless))
        artifact, creature = [0.0, 0.1, 0.0, 0.0], [0.2, 0.0, 0.0, 0.0]
        self.assertEqual([round(x, 6) for x in state[12:20]],
                         (artifact + creature) if actor_is_p0 else (creature + artifact))
        self.assertAlmostEqual(state[20], 0.3, places=6)
        self.assertEqual([round(state[21], 6), round(state[22], 6)], [[0.2, 0.5], [0.5, 0.2]][mine])
        self.assertEqual(state[23:25], [[0.0, 1.0], [1.0, 0.0]][mine])
        self.assertEqual(state[25], 1.0)
        self.assertEqual(state[26:28], [0.0, 0.25] if actor_is_p0 else [0.25, 0.0])
        del theirs

    def test_history_columns(self):
        me = 0 if self.obs["acting_player"] == "p0" else 1
        history = copy.deepcopy(PLAIN_HISTORY)
        history.update({"turn_sequence": 40, "turns_begun": [20, 19], "consecutive_turn": True,
                        "attacked": [False, False], "creature_died": True, "lost_life": [False, False]})
        history["attacked"][1 - me] = True
        history["lost_life"][me] = True
        history["tutor"] = [None, None]
        history["tutor"][me] = {"status": "tracked", "depth": 2, "draws_since": 9}
        history["tutor"][1 - me] = {"status": "drawn_or_removed", "depth": 0, "draws_since": 1}
        obs = with_extension(self.obs, {self.arena: {"entered_turns_ago": 1}}, history=history)
        new = encode(obs)
        self.assert_v8_plus_columns(obs, new)
        state = new.state[S:].tolist()
        self.assertEqual(state[28], 1.0)
        self.assertEqual(state[29:31], [1.0, 1.0])
        self.assertEqual(state[31:37], [1.0, 0.0, 1.0, 1.0, 1.0, 0.0])
        self.assertEqual(state[37:44], [0.0, 0.0, 1.0, 0.0, 0.0, 0.25, 1.0])
        self.assertEqual(state[44:51], [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.125])
        row = new.object_features[node_of(obs, self.arena), O:].tolist()
        self.assertEqual(row[25:29], [1.0, 0.0, 1.0, 0.125])
        self.assertEqual(row[29:33], [0.0, 0.0, 0.0, 0.0])
        # Ages saturate at the bound; a battlefield card must carry one.
        far = encode(with_extension(self.obs, {self.arena: {"entered_turns_ago": 30}}))
        self.assertEqual(far.object_features[node_of(obs, self.arena), O + 28].item(), 1.0)
        with self.assertRaises(v12.FeatureSchemaError):
            encode(with_extension(self.obs, {self.arena: {"entered_turns_ago": None}}))

    def card_in(self, obs: dict) -> dict:
        return next(card for card in public_cards(obs) if card["stable"]["arena_id"] == self.arena)

    def assert_same_tensors(self, left: v12.EncodedDecision, right: v12.EncodedDecision) -> None:
        for name in (*TENSORS, "pairing_node_indices"):
            self.assertTrue(torch.equal(getattr(left, name), getattr(right, name)), name)

    def test_a_pending_effect_beside_waiting_triggers_encodes(self):
        """mtg-kernel/mtg-kernel#1111: Rust's engine resolves an effect while
        triggers wait (Brainstorm's put-back beside a drawn card's miracle
        trigger) and the native encoder encodes it. V7's coexistence table
        permits a pending effect only alone; V12's copy also permits it
        beside waiting pending triggers, and nothing else beside it."""
        obs = with_extension(self.obs)
        actor = obs["acting_player"]
        source = copy.deepcopy(obs["projection"]["battlefield"][0][0]["stable"])
        engine = obs["projection"]["engine_context"]
        engine["current_stage"] = "pending_effect"
        engine["pending_effect"] = {"source": source, "controller": actor,
                                    "choice": {"choice_kind": "options", "player": actor,
                                               "structural_path": [0], "option_count": 2}}
        obs["extensions"]["historical_public_sources"] = [
            {"context": {"kind": "pending_effect"}, "source": source, "stack_item_kind": "triggered_ability"}]
        actions = [{"schema_version": 5, "selected_index": index, "stable_id": f"legal-action-v5:option-{index}",
                    "display_text": None,
                    "semantic": {"action_kind": "choose_effect_option", "actor": actor,
                                 "source": copy.deepcopy(source), "option_index": index, "option_count": 2}}
                   for index in range(2)]
        alone = v12.encode_decision(copy.deepcopy(obs), actions)
        engine["pending_triggers"] = [{"source": source, "controller": actor, "kicked": False,
                                       "trigger_kind": "triggered_ability"}]
        waiting = v12.encode_decision(copy.deepcopy(obs), actions)
        self.assertEqual(waiting.state.shape, alone.state.shape)
        self.assertFalse(torch.equal(waiting.state, alone.state), "the waiting trigger is encoded")
        # The exception is the effect's own stage: a discard beside it still
        # refuses (it ranks first, and nothing may wait beside a discard but
        # triggers).
        engine["pending_discard"] = {"player": actor, "count": 1, "resume_stage": "finish_activation",
                                     "resume_source": None}
        engine["current_stage"] = "pending_discard"
        with self.assertRaisesRegex(v12.FeatureSchemaError, "permitted Rust coexistence shape"):
            v12.encode_decision(copy.deepcopy(obs), actions)

    def test_a_pending_activation_s_chosen_object_costs_are_checked_and_dropped(self):
        """mtg-kernel/mtg-kernel#1122: Rust's pending-activation view carries
        the chosen object costs (``object_cost_chosen``, e.g. the creatures
        tapped to Crew), which no native FlatV9 tensor reads. V12 checks and
        drops them, so the decision encodes as it does without them."""
        obs = with_extension(self.obs)
        battlefield = obs["projection"]["battlefield"][0]
        engine = obs["projection"]["engine_context"]
        engine["current_stage"] = "pending_activation"
        engine["pending_activation"] = {"source": copy.deepcopy(battlefield[0]["stable"]),
                                        "controller": obs["acting_player"], "ability_index": 0,
                                        "chosen_targets": [], "cost_discard_paid": None}
        plain = encode(obs)
        chosen = copy.deepcopy(obs)
        chosen["projection"]["engine_context"]["pending_activation"]["object_cost_chosen"] = [
            copy.deepcopy(battlefield[-1]["stable"])]
        # The caller's own observation goes to the encoder (``encode`` would
        # pass a copy), and it must come back unchanged.
        before = copy.deepcopy(chosen)
        self.assert_same_tensors(v12.encode_decision(chosen, legal_actions()), plain)
        self.assertEqual(chosen, before, "the caller's observation is unchanged")
        for invalid in ({"arena_id": 1}, None):
            broken = copy.deepcopy(chosen)
            broken["projection"]["engine_context"]["pending_activation"]["object_cost_chosen"] = (
                None if invalid is None else [invalid])
            with self.assertRaises(v12.FeatureSchemaError):
                encode(broken)

    def test_the_hand_rule_is_named_or_absent(self):
        """Issue 1400: ``hand_rule`` names a game that keeps hands by name.
        Where no card from the opponent's hand is shown, both rules give the
        same tensors. Any other value refuses."""
        plain = with_extension(self.obs)
        named = copy.deepcopy(plain)
        named["extensions"]["flat_v9"]["hand_rule"] = v12.HAND_RULE_BY_NAME
        before = copy.deepcopy(named)
        self.assert_same_tensors(v12.encode_decision(named, legal_actions()), encode(plain))
        self.assertEqual(named, before, "the caller's observation is unchanged")
        for value in (None, True, "", "hand_departures_by_name_v1", "hand_knowledge_by_name_v3"):
            named["extensions"]["flat_v9"]["hand_rule"] = value
            with self.subTest(value=value), self.assertRaisesRegex(v12.FeatureSchemaError, "hand_rule"):
                encode(named)

    def test_a_shown_hand_card_has_a_row_of_its_own_by_name(self):
        """Issue 1400: the opponent used an ability of a card in hand and
        paid with a card that is in that hand now, and the actor knows both.
        Card by card, the stack entry and the paid cost name the known cards.
        By name each of them has a row of its own, behind the common rows and
        with the same card, and a known card keeps only its own edge."""
        plain = with_extension(self.obs)
        self.assertEqual(plain["acting_player"], "p0")
        used, paid = stable_ref(115, 32, "p1", "Hand"), stable_ref(116, 33, "p1", "Hand", 1)
        plain["known_hand_cards"][1] = [{"stable": copy.deepcopy(card), "card_name": ""} for card in (used, paid)]
        stack = plain["projection"]["stack"]
        stack.append({**copy.deepcopy(stack[0]), "stack_index": 1, "source": used, "controller": "p1", "targets": [],
                      "stack_item_kind": "activated_ability", "cast_method": None, "paid_cost_refs": [paid]})
        plain["extensions"]["historical_public_sources"] = [
            {"context": {"kind": "stack", "stack_index": 1}, "source": copy.deepcopy(used),
             "stack_item_kind": "activated_ability"}]
        named = copy.deepcopy(plain)
        named["extensions"]["flat_v9"]["hand_rule"] = v12.HAND_RULE_BY_NAME
        linked, own = encode(plain), encode(named)

        count = len(linked.object_card_ids)
        self.assertEqual(own.object_card_ids.tolist(), [*linked.object_card_ids.tolist(), 34, 33])
        known = [linked.object_card_ids.tolist().index(token) for token in (33, 34)]
        for encoded, wanted in ((linked, {(known[0], known[0]), (known[1], known[1]), (known[0], known[1])}),
                                (own, {(known[0], known[0]), (known[1], known[1])})):
            pairs = set(zip(encoded.edge_source_indices.tolist(), encoded.edge_target_indices.tolist()))
            self.assertEqual({pair for pair in pairs if set(pair) & set(known)}, wanted)
        pairs = list(zip(own.edge_source_indices.tolist(), own.edge_target_indices.tolist()))
        self.assertIn((count + 1, count), pairs, "the ability's row names the paid card's row")
        for name in ("edge_features", "action_features"):
            self.assertTrue(torch.equal(getattr(linked, name), getattr(own, name)), name)

    def test_descriptor_and_rust_identity_match_the_source(self):
        directory = ROOT / "data" / "flat_policy_v9"
        descriptor_bytes = (directory / "feature_contract_v9.json").read_bytes()
        descriptor = json.loads(descriptor_bytes)
        source = (ROOT / "python" / "mtg_kernel_rl" / "features_v12.py").read_bytes()
        self.assertEqual(descriptor["features_source_sha256"], hashlib.sha256(source).hexdigest())
        self.assertEqual(descriptor["feature_contract_digest"], v12.feature_contract_fingerprint())
        self.assertEqual(descriptor["feature_encoding_digest"], v12.encoding_contract_fingerprint())
        identity = (directory / "feature_identity.rs").read_text()
        self.assertIn(hashlib.sha256(descriptor_bytes).hexdigest(), identity)
        self.assertIn(v12.feature_contract_fingerprint(), identity)
        self.assertNotEqual(v12.feature_contract_fingerprint(), v11.feature_contract_fingerprint())


class RustParityTests(unittest.TestCase):
    """Rust FlatV9 cases (``flat_v9_parity_cases_for_python`` in
    ``flat_policy_v6_tests.rs``) read from ``MTG_KERNEL_FLAT_V9_PARITY_OUT``;
    the checked-in golden fixture follows the contract freeze."""

    def test_flat_v9_refuses_phased_out_projection(self):
        obs = with_extension(in_game())
        self.assertNotIn("phased_out", obs["projection"])
        obs["projection"]["phased_out"] = [{"card": copy.deepcopy(public_cards(obs)[0])}]
        with self.assertRaisesRegex(v12.FeatureSchemaError, "phased_out"):
            encode(obs)

    def test_flat_arrays_do_not_define_the_python_layout(self):
        from dataclasses import replace
        from unittest.mock import patch

        from flat_v9_exports import native_tensors, tensor_bits
        from test_features_v12_action_coverage import outcome

        obs = with_extension(in_game())
        actions = legal_actions()
        encoded = v12.encode_decision(obs, actions)
        names = (*TENSORS, "pairing_node_indices")
        raw = {name: getattr(encoded, name).flatten().tolist() for name in names}
        case = {"observation": obs, "legal_actions": actions, "tensor": raw}
        fixture = {"feature_contract_digest": v12.feature_contract_fingerprint(), "cases": [case]}
        self.assert_rust_matches(fixture)
        self.assertEqual(outcome(case), "matches")
        pairs = encoded.pairing_node_indices
        self.assertEqual(pairs.shape, (0, 2))
        self.assertNotEqual(tensor_bits(pairs), tensor_bits(pairs.flatten()))
        self.assertNotEqual(tensor_bits(pairs), tensor_bits(pairs.to(torch.float64)))
        for name, wrong in (
            ("state", encoded.state.unsqueeze(0)),
            ("object_features", encoded.object_features.flatten()),
            ("edge_features", encoded.edge_features.to(torch.float64)),
            ("object_groups", encoded.object_groups.to(torch.int32)),
            ("action_features", encoded.action_features.flatten()),
            ("action_ref_features", encoded.action_ref_features.flatten()),
            ("pairing_node_indices", encoded.pairing_node_indices.flatten()),
        ):
            with self.subTest(name=name), patch.object(
                v12, "encode_decision", return_value=replace(encoded, **{name: wrong})
            ):
                with self.assertRaisesRegex(AssertionError, name):
                    self.assert_rust_matches(fixture)
                self.assertIn(f"differs: {name}", outcome(case))

        for name, wrong in (
            ("pairing_node_indices", [0]),
            ("state", [False, *raw["state"][1:]]),
            ("object_groups", [True, *raw["object_groups"][1:]]),
            ("edge_target_indices", [*raw["edge_target_indices"], 0]),
        ):
            with self.subTest(wire=name), self.assertRaisesRegex(AssertionError, name):
                native_tensors({**case, "tensor": {**raw, name: wrong}}, encoded)

    def test_t13_visits_keep_their_reset_binding_before_parity(self):
        """Four synthetic caller-bound visits, each live and rebuilt.

        The first ordinary decisions have no hand ambiguity. Compare both
        modes on that control only. A bare case names its game's hand rule,
        but the encoder cannot authenticate an arbitrary recorded visit.
        """
        from unittest.mock import patch

        from flat_v9_exports import export_path

        path = export_path("MTG_KERNEL_FLAT_V9_T13_PARITY_OUT")
        document = json.loads(Path(path).read_text())
        self.assertEqual(document["schema"], "flat-v9-t13-test-visits-1")

        def compact(value):
            return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()

        def digest(value):
            return hashlib.sha256(compact(value)).hexdigest()

        # Keep the test caller's schedule here, independent of the exported
        # labels, observations and tensors. Only basic IDs come from the build.
        decks = document["parents"][0]["episodes"][0]["registered"]
        ids = [deck["mainboard"][0] for deck in decks]
        self.assertEqual(len(ids), 2)
        self.assertTrue(all(type(i) is int and 0 <= i <= 65535 for i in ids))
        self.assertNotEqual(*ids)
        decks = [{"label": name, "mainboard": [i] * 40, "sideboard": []}
                 for name, i in zip(("Island", "Plains"), ids)]
        contract = v12.feature_contract_fingerprint()
        source = {
            "play_import": {"path": "synthetic-import", "sha256": "ef" * 32},
            "feature_transfer": {"expected_feature_contract_digest": contract,
                                 "expected_feature_encoding_digest": v12.encoding_contract_fingerprint()},
            "checkpoint": {"path": "synthetic-checkpoint", "sha256": "ab" * 32},
        }
        parents = []
        for named in (False, True):
            profile = {"cube_hand_profile": "cube-hand/v2", "hand_knowledge_by_name_v2": True} if named else {}
            episodes = [{
                "id": f"t13-synthetic-{seat}", "seed": 0x1342_0013_0000 + seat,
                "learner_seat": seat, "starting_player": 0, "postboard": False,
                "registered": decks, "selected": decks, "deck_format": "limited40-v1",
                "opening": "london-v1", "mulligan_modes": ["learned"] * 2,
                "priority_windows": ["engine-windows-v1"] * 2, "max_stack_objects": 128,
                "max_physical_decisions": 16384, "max_policy_steps": 32768,
                "flat_v9": True, "cube_flat_action_contract": True, **profile,
            } for seat in (0, 1)]
            parent = {"schema": "cube-t13-part/v2" if named else "cube-t13-part/v1",
                      "arm": "uniform", "first_key": 9998, "episodes": episodes, "source": source, **profile}
            if named:
                parent["expected_model"] = {"kind": "id-only", "checkpoint_sha256": "ab" * 32,
                                            "tensor_state_sha256": "cd" * 32}
            parents.append(parent)

        def compare(inputs, visits):
            self.assertEqual(compact(inputs), compact(parents), "T13 parents")
            self.assertEqual(len(visits), 4)
            cases = []
            for i, visit in enumerate(visits):
                position, mode = divmod(i, 2)
                parent = parents[mode]
                expected = {
                    "part_sha256": digest(parent), "episode_sha256": digest(parent["episodes"][position]),
                    "position": position, "key": 9998 + position, "answers": [0, 0],
                    "actor": "p0", "episode_id": 1, "step": 2, "physical": 2, "substep": [0, 1],
                }
                self.assertEqual(compact(visit.get("binding")), compact(expected), f"T13 binding {i}")
                self.assertEqual(len(visit["cases"]), 2)
                for step, case in zip((2, 0), visit["cases"]):
                    obs = case["observation"]
                    self.assertEqual((obs["acting_player"], obs["step_index"], obs["physical_decision_id"]),
                                     (expected["actor"], step, step))
                    self.assertTrue(case["legal_actions"])
                    cases.append(case)
            self.assert_rust_matches({"feature_contract_digest": contract, "cases": cases})

        inputs, visits = document["parents"], document["visits"]
        compare(inputs, visits)
        for old, fresh in ((0, 1), (2, 3)):
            # The cases differ only by the key that names the rule by name.
            named = copy.deepcopy(visits[fresh]["cases"])
            for case in named:
                rule = case["observation"]["extensions"]["flat_v9"].pop("hand_rule")
                self.assertEqual(rule, v12.HAND_RULE_BY_NAME)
            self.assertEqual(visits[old]["cases"], named)
        with patch.object(v12, "encode_decision") as encoder:
            stripped = copy.deepcopy(inputs)
            del stripped[1]["episodes"][0]["hand_knowledge_by_name_v2"]
            for wrong in (inputs[:1], inputs[::-1], stripped):
                with self.assertRaisesRegex(AssertionError, "T13 parents"):
                    compare(wrong, visits)
            for wrong in (None, visits[2]["binding"], {**visits[3]["binding"], "position": True}):
                with self.assertRaisesRegex(AssertionError, "T13 binding 3"):
                    compare(inputs, [*visits[:3], {**visits[3], "binding": wrong}])
            encoder.assert_not_called()

    def test_hand_pairs_match_under_both_hand_rules(self):
        """Issue 1400: each pair is one decision, in a game that keeps hands
        card by card and in one that keeps them by name, with two owner
        controls.

        These are deliberately constructed live decisions, separate from T13.
        The inputs differ only by the key that names the rule, and V12 gives
        each game's graph. Without the key it would give the original graph,
        which lacks the rows that a game by name needs.
        """
        from flat_v9_exports import export_path, native_arrays, tensor_bits

        path = export_path("MTG_KERNEL_FLAT_V9_HAND_PAIRS_OUT")
        fixture = json.loads(Path(path).read_text())
        self.assertEqual(fixture["schema"], "flat-v9-hand-pairs-1")
        pairs = fixture["pairs"]
        expected = [(kind, actor) for i in (0, 1) for kind, actor in
                    (("miracle", i), ("owner", i), ("nightmare", 1 - i))]
        self.assertEqual([(p["kind"], p["actor"]) for p in pairs], expected)
        self.assertTrue(all(type(p["actor"]) is int for p in pairs))

        def graph(kind, named, case):
            self.assertEqual(case["rust"], "Encodes")
            arrays = native_arrays(case)
            if kind == "miracle":
                count = 4 if named else 3
                sources = targets = [1, 2, 3 if named else 1]
            elif kind == "owner":
                count, sources, targets = 5, [4] * 4, [2, 3, 0, 4]
            else:
                count = 6 if named else 5
                sources = [0] + [count - 1] * 4
                targets = [0, 2, 3, 4 if named else 0, count - 1]
                self.assertEqual(tuple(arrays["action_ref_features"].shape), (0, 25))
            self.assertEqual(arrays["object_node_ids"].tolist(), list(range(count)), "node order")
            self.assertEqual(arrays["edge_source_indices"].tolist(), sources)
            self.assertEqual(arrays["edge_target_indices"].tolist(), targets)
            self.assertEqual(tuple(arrays["pairing_node_indices"].shape), (0, 2))
            return arrays

        def differences(encoded, arrays):
            changed = {}
            for name, expected in arrays.items():
                actual = getattr(encoded, name)
                if tensor_bits(actual) == tensor_bits(expected):
                    continue
                if actual.shape != expected.shape or actual.dtype != expected.dtype:
                    changed[name] = (actual.shape, actual.dtype, expected.shape, expected.dtype)
                    continue
                if actual.dtype == torch.float32:
                    actual, expected = actual.view(torch.int32), expected.view(torch.int32)
                index = tuple((actual != expected).nonzero()[0].tolist())
                changed[name] = (index, actual[index].item(), expected[index].item())
            return changed

        for pair in pairs:
            kind, actor = pair["kind"], pair["actor"]
            with self.subTest(kind=kind, actor=actor):
                original, named = pair["original"], pair["by_name"]
                inputs = [(case["observation"], case["legal_actions"]) for case in (original, named)]
                before = json.dumps(inputs)
                unnamed = copy.deepcopy(inputs[1])
                rule = unnamed[0]["extensions"]["flat_v9"].pop("hand_rule")
                self.assertEqual(rule, v12.HAND_RULE_BY_NAME)
                self.assertEqual(json.dumps(unnamed), json.dumps(inputs[0]))
                self.assertEqual(inputs[0][0]["acting_player"], f"p{actor}")
                self.assertTrue(inputs[0][1])
                linked = graph(kind, False, original)
                fresh = graph(kind, True, named)
                if kind != "owner":
                    with self.assertRaisesRegex(AssertionError, "node order"):
                        graph(kind, False, named)
                old, new = (v12.encode_decision(*arguments) for arguments in inputs)
                self.assertEqual(json.dumps(inputs), before)
                self.assertEqual(differences(old, linked), {})
                self.assertEqual(differences(new, fresh), {})
                without_the_key = differences(old, fresh)
                if kind == "owner":
                    self.assertEqual(without_the_key, {})
                else:
                    self.assertTrue({"object_node_ids", "edge_source_indices", "edge_target_indices"}
                                    <= without_the_key.keys(), without_the_key)

    def test_rust_cases_match_bit_for_bit(self):
        from flat_v9_exports import export_path

        path = export_path("MTG_KERNEL_FLAT_V9_PARITY_OUT")
        fixture = json.loads(Path(path).read_text())
        self.assertEqual(fixture["schema"], "flat-policy-v9-parity-cases-1")
        seats = ("p0", "p1")
        keys = []
        for case in fixture["cases"]:
            observation = case["observation"]
            actor = observation["acting_player"]
            self.assertIn(actor, seats)
            opponent = observation["projection"]["battlefield"][1 - seats.index(actor)]
            # The exported card names are elided. Lotus Petal is the only
            # artifact on the opponent's battlefield in charge_fixture_v1.
            artifacts = [card for card in opponent if card["characteristics"]["type_flags"]["artifact"]]
            self.assertEqual(len(artifacts), 1, f"{actor}: expected one Lotus Petal")
            keys.append((actor, artifacts[0]["counters"].get("charge", 0)))
        self.assertCountEqual(keys, [(seat, charge) for seat in seats for charge in (0, 3)])
        self.assert_rust_matches(fixture)

    def test_cube_rust_cases_match_bit_for_bit(self):
        from flat_v9_exports import export_path

        path = export_path("MTG_KERNEL_FLAT_V9_CUBE_PARITY_OUT")
        fixture = json.loads(Path(path).read_text())
        self.assertEqual(fixture["schema"], "flat-policy-v9-cube-parity-cases-1")
        self.assertEqual([case["label"] for case in fixture["cases"]],
                         ["shroud-p0", "shroud-p1", "queued-copy", "extra-consecutive", "extra-other-seat",
                          "ninja-0-0-0", "ninja-0-0-1", "ninja-0-1-1", "ninja-0-0-2", "ninja-0-1-2",
                          "ninja-1-1-0", "ninja-1-1-1", "ninja-1-0-1", "ninja-1-1-2", "ninja-1-0-2",
                          "cauldron-menu-0", "cauldron-pending-0", "cauldron-stack-0",
                          "cauldron-menu-1", "cauldron-pending-1", "cauldron-stack-1"])
        self.assert_rust_matches(fixture)

    def assert_rust_matches(self, fixture):
        from flat_v9_exports import native_tensors

        self.assertEqual(fixture["feature_contract_digest"], v12.feature_contract_fingerprint())
        self.assertTrue(fixture["cases"])
        for index, case in enumerate(fixture["cases"]):
            # Every tensor and the pairing, never only the names a case
            # supplies (round 7 pre-review, finding 3).
            self.assertEqual(sorted(case["tensor"]), sorted((*TENSORS, "pairing_node_indices")),
                             f"case {index}: the exported tensors")
            encoded = v12.encode_decision(case["observation"], case["legal_actions"])
            for name, want in native_tensors(case, encoded).items():
                actual = getattr(encoded, name)
                if actual.dtype == torch.float32:
                    self.assertTrue(torch.equal(actual.view(torch.int32), want.view(torch.int32)),
                                    f"case {index} {name}")
                else:
                    self.assertTrue(torch.equal(actual, want), f"case {index} {name}")


if __name__ == "__main__":
    unittest.main()
