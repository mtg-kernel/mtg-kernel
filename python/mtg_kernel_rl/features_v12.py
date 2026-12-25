"""FlatV9: the Cube feature contract (M2 task T6) on FlatV8.

The frozen features_v11.py (FlatV8) encoder supplies every tensor of a
*relaxed* observation, and FlatV9 appends columns:

- **Relaxed observation.** :func:`sanitize_observation` clears exactly the
  public fields the FlatV8 encoder refuses or ignores and FlatV9 encodes
  itself: ``projection.creatures_attacked_this_turn``,
  ``projection.poison_counters``, ``projection.restricted_mana``,
  ``projection.public_shroud`` and ``projection.turn_schedule``; each public card's charge counters,
  ``creature_upgrade`` and ``characteristics.effective_identity``; each exile
  play permission's ``without_mana_cost``, and an
  ``until_holders_next_end_step`` expiry reads ``end_of_turn``; and
  ``projection.engine_context.planeswalkers``. Four more came with issue
  1606: each public card's oil counters, a ``characteristics.legend_rules``
  that only says toxic 1, a pending activation's ``loyalty_x`` and a pending
  creature choice's ``creature_options``. Under an extra-turn schedule
  ``projection.turn`` becomes its occurrence and goads expiring at 0 expire
  at it, since turn-keyed fields hold the occurrence. The Rust
  encoder clears the same fields of its typed observation
  (``flat_policy_v6.rs``, ``sanitize_observation_v1``).
- **Object columns** (``OBJECT_EXTRA_DIM``, appended to every object row): a
  public card's (battlefield, graveyard, exile) planeswalker type, loyalty,
  charge counters, seven keyword bits FlatV8 lacks, exile play permissions,
  effective identity and creature upgrade; zeros on every other row.
- **State columns** (``STATE_EXTRA_DIM``, appended to the state row):
  restricted mana by seat, color and restriction class, creatures attacked
  this turn, poison and Ninja emblem counts, player shroud, the extra-turn
  schedule, and the public provenance of granted abilities.

- **History columns** (object and state, ``flat_v9_history_v1.rs``): the
  exact turn of each battlefield entry and plot (turns ago, from a turn
  sequence that advances on every actual turn, issue 740), turns begun by
  each seat, consecutive turns, this turn's attacks, creature deaths and life
  loss, and each library's identity-free tutor marker with draws since.

Facts the observation does not carry come from ``extensions.flat_v9``
(``FlatV9ExtensionV1``): per public card, its extra keyword bits, its
planeswalker type, loyalty and turn ages; the turn's attack count; and the
history facts and granted-ability records. Granted actions keep the native
Cube host and donor rows. The remaining tensors equal those of the relaxed
FlatV8 observation bit for bit.
"""
from __future__ import annotations

import copy
import hashlib
import json
from dataclasses import dataclass, field, replace
from types import FunctionType
from typing import Any

import torch

from . import features_v7 as frozen_v4
from . import features_v11 as predecessor

FeatureSchemaError = predecessor.FeatureSchemaError
FeatureSchema = predecessor.FeatureSchema
FEATURE_SCHEMA_VERSION = "actor-relative-v12-python-3"
FEATURE_REGISTRY_VERSION = "rust-observation-v12-action-v8-registry-2"
ENCODING_CONTRACT_VERSION = "actor-relative-node-graph-23-cube-action-coverage"
MODEL_CONTRACT_VERSION = predecessor.MODEL_CONTRACT_VERSION
PREDECESSOR_STATE_FEATURE_DIM = predecessor.STATE_FEATURE_DIM
PREDECESSOR_OBJECT_FEATURE_DIM = predecessor.OBJECT_FEATURE_DIM
OBJECT_EXTRA_DIM = 33
GRANTED_ABILITY_HASH_DIM = 16
STATE_EXTRA_DIM = 55 + GRANTED_ABILITY_HASH_DIM
AGE_BOUND = 8
TURN_SEQUENCE_BOUND = 32
TURNS_BEGUN_BOUND = 16
TUTOR_STATUSES = ("none", "on_top", "buried", "drawn_or_removed", "invalidated")
STATE_FEATURE_DIM = PREDECESSOR_STATE_FEATURE_DIM + STATE_EXTRA_DIM
OBJECT_FEATURE_DIM = PREDECESSOR_OBJECT_FEATURE_DIM + OBJECT_EXTRA_DIM
EDGE_FEATURE_DIM = predecessor.EDGE_FEATURE_DIM
ACTION_FEATURE_DIM = predecessor.ACTION_FEATURE_DIM
ACTION_REF_FEATURE_DIM = predecessor.ACTION_REF_FEATURE_DIM

EXTRA_KEYWORDS = ("islandwalk", "flash", "cant_be_blocked", "toxic", "shroud",
                  "protection_from_everything", "infect")
OBJECT_COLUMNS = (
    "planeswalker", "loyalty/10", "charge_counters/10",
    *(f"keyword_{name}" for name in EXTRA_KEYWORDS),
    "exile_permission_self", "exile_permission_opponent", "exile_permission_without_mana_cost",
    "exile_permission_until_next_end_step",
    "effective_identity", "effective_identity_mana_value/10", "effective_identity_legendary",
    "effective_identity_names/4",
    "creature_upgrade", "creature_upgrade_finality/10", "creature_upgrade_temporary_creature",
    "creature_upgrade_keyword_grants/8", "creature_upgrade_keyword_losses/8",
    "creature_upgrade_combat_impulse", "creature_upgrade_haste_blockers_only",
    "entered", "entered_this_turn", "entered_previous_turn", f"entered_turns_ago/{AGE_BOUND}",
    "plotted", "plotted_this_turn", "plotted_previous_turn", f"plotted_turns_ago/{AGE_BOUND}",
)
MANA_COLORS = ("W", "U", "B", "R", "G", "C")
RESTRICTION_CLASSES = {
    "CreatureSpell": 0, "CreatureSpellOrCreatureAbility": 0, "CreatureSpellOfChosenTypeV1": 0,
    "ChosenCreatureTypeV60": 0,
    "ArtifactSpellV1": 1, "PowerstoneV1": 1,
    "NoncreatureSpellV1": 2,
    "LegendarySpell": 3, "Unrestricted": 3, "ColorlessEldraziSpellV1": 3, "SpellWithSubtype": 3,
}
STATE_COLUMNS = (
    *(f"self_restricted_{color}/10" for color in MANA_COLORS),
    *(f"opponent_restricted_{color}/10" for color in MANA_COLORS),
    *(f"self_restricted_class_{c}/10" for c in ("creature", "artifact", "noncreature", "other")),
    *(f"opponent_restricted_class_{c}/10" for c in ("creature", "artifact", "noncreature", "other")),
    "creatures_attacked_this_turn/10", "self_poison/10", "opponent_poison/10",
    "self_shroud", "opponent_shroud",
    "extra_turn_in_progress", "self_queued_extra_turns/4", "opponent_queued_extra_turns/4",
    f"turn_sequence/{TURN_SEQUENCE_BOUND}", f"self_turns_begun/{TURNS_BEGUN_BOUND}",
    f"opponent_turns_begun/{TURNS_BEGUN_BOUND}", "consecutive_turn",
    "self_attacked_this_turn", "opponent_attacked_this_turn", "creature_died_this_turn",
    "self_lost_life_this_turn", "opponent_lost_life_this_turn",
    *(f"{seat}_tutor_{column}" for seat in ("self", "opponent")
      for column in (*TUTOR_STATUSES, f"depth/{AGE_BOUND}", f"draws_since/{AGE_BOUND}")),
    "self_ninja_emblems/10", "opponent_ninja_emblems/10",
    "pending_granted_ability", "stack_granted_abilities/128",
    *(f"granted_ability_context_hash_{i}" for i in range(GRANTED_ABILITY_HASH_DIM)),
)
assert len(OBJECT_COLUMNS) == OBJECT_EXTRA_DIM and len(STATE_COLUMNS) == STATE_EXTRA_DIM

# ``extensions.flat_v9.hand_rule`` of a game that keeps hands by name (issue
# 1400). A game that keeps them card by card has no such key.
HAND_RULE_BY_NAME = "hand_knowledge_by_name_v2"

EncodedDecision = predecessor.EncodedDecision


def _digest(value: Any) -> str:
    raw = json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()


# FlatV9 action coverage (design FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md and its
# C/R addendum v3): the forms, relaxations, addition order, public tie rules
# and issuer evidence both fingerprints declare (A6).
ACTION_COVERAGE_CONTRACT = {
    "design": "FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md sha256 "
              "42fc0b441ce9864e3568d6ff3dcd447bf5512918075320f139ed8a44806d7bd1",
    "addendum": "FLAT-V9-ACTION-COVERAGE-ADDENDUM-CR-v3.md sha256 "
                "ce114de52feca73003bcad09a474eac8b102b13ccf78c602976d46a5c211402b",
    "relaxed": ["engine_context.pending_legend_rule, after validation",
                "stack[].targets stack_item entries, after validation",
                "object_relations exiled_by entries equal to an exported departed hideaway link",
                "pending_spell_copy.inherited_target controller, under the live-controller conditions",
                "known_face_down_cards, as the native per-seat grant, extended across each incarnation",
                "engine_context.pending_activation.loyalty_x, which the target rows carry",
                "engine_context.pending_effect.choice.creature_options, which the option rows carry"],
    "extension": {"ward_life_payments": ["pending", "queued"],
                  "interposed_effect_choice": ["issuer", "source", "option_count", "evidence"],
                  "departed_hideaway_links": ["object", "exiled_by"],
                  "copy_entry_choice": ["step", "producer_stack_index", "entrant", "actor", "candidates",
                                        "option_count", "donor", "meaning", "colors", "cards"]},
    "validator": "features_v7.py validators with the enumerated exceptions (a)-(k) of B26 and ruling B-F; "
                 "(k): a pending effect may stand beside pending triggers",
    "validator_addition": "(l): the optional cost to return a permanent is asked at once, beside the decline alone; "
                          "its source is a permanent's ability, not a spell on the stack, and neither the discard "
                          "nor the land sacrifice is payable",
    "refused": "a menu with activate_replaced_mana_ability_v1, the row of a land tap whose mana another card "
               "replaces, in both forms: one black mana (Contamination), or one colorless mana in place of two "
               "or more (Damping Sphere). The whole menu is refused",
    "refused_observations": "public values without a column, among them a net counter and characteristics.legend_rules "
                            "that say more than toxic 1 (a color grant of Skrelv, Defector Mite; the protection from "
                            "Werewolves of Katilda, Dawnhart Prime)",
    "families": {
        "I": "interposed menus keep their generic rows, proven by the marker and its issuer evidence",
        "L": "choose_legend_permanent rows and member edges, members in public battlefield order",
        "S": "choose_target with target kind 3, StackTarget edges, captured-identity rows, rule H",
        "W": "life Ward subroles 38 and 39 with the typed successor's layout and order",
        "P": "attack target, damage range, exile-from-hand cost, single option, Doomsday selection, "
             "forced menace inclusions, staged trigger order, pending-trigger history records and face-down "
             "grants; the X of a loyalty ability's -X, the craft material cost, the optional cost to return a "
             "permanent, and creature choices",
        "C": "a physical Phyrexian Metamorph's noncast copy and option menus, bound to the checkpoint's "
             "choice; option rows carry the copied donor",
        "R1": "a departed hideaway link dropped on the exact exported pair",
        "R2/R3": "an ordinary action object carries the card its actor may see",
        "IR": "the inherited copy target's live controller when the raw targets agree and the chooser "
              "controls it",
    },
    "issuer_evidence": {
        "miracle": "n = 2; source in own hand",
        "painter": "n = 5; own battlefield source without a chosen color",
        "multiversal_passage_type": "n = 5",
        "entry_life_payment": "fee 2 or 3; n = 2 when life covers the fee, else 1; own battlefield land",
        "mox_diamond": "n = 1 + the ordered hand lands, each in own hand",
        "phantasmal_image_copy": "n = 1 + the creature permanents, P0's battlefield first, the Image excluded",
        "superior_spider_man_copy": "n = 1 + the nontoken creature cards, P0's graveyard first",
        "vivi_ornitier": "n = the consecutive splits of one amount between two colors",
    },
    "public_tie_rules": {
        "legend": "(group, the member's rank in its controller's battlefield list)",
        "stack_targets": "action rows by targeted stack index; edges by (targeting index, slot)",
        "appended_rows": "search rows, then historical record nodes in record order, then captured-identity "
                         "rows at their first (targeting index, slot)",
        "search": "inside a tied class, cards the chooser knows first, by known position",
        "life_ward": "pending, then queued in strictly increasing stack index",
    },
}
ACTION_COVERAGE_ENCODING = {
    "addition_order": "after every FlatV8 edge: StackTarget (S), life Ward 38 then 39 (W), legend 41 (L)",
    "legend_row": "choose_target; one TargetObject(keep); option_index public rank, option_count group size, "
                  "number group index; canonical choose_legend_permanent with keep_ordinal, group_index, "
                  "group_size",
    "legend_edge": "self edge, pending_context, primary group, secondary 41, associated rank, extra "
                   "[controller self, controller opponent, kept, decided, current]",
    "stack_target_row": "choose_target, target kind 3 as the object columns; Source then the entry's "
                        "TargetObject; mode_index kind of three, mode_count 3, number stack index, columns 52 "
                        "and 53 zero, value flag when the captured card differs; canonical target stack_item "
                        "with stack_index, kind, controller, captured source and public_source_differs",
    "stack_target_edge": "stack_target, primary targeting index, secondary slot, associated stack index + 1 or "
                         "0 once departed, extra [1, live, kind (3), controller self, controller opponent, "
                         "captured differs]",
    "captured_identity_row": "stack_target group, target source kind, captured card, owner, controller and zone, "
                             "ordinal 65536 * targeting index + slot, no details",
    "rule_h": "one detached pending-context row per hidden Stack or PendingEffect record on stack-item "
              "decisions, at its record's key",
    "life_ward_edge": "pending_context, primary targeting index, secondary 38 or 39, associated 0 or the "
                      "trigger index, extra payer (3) and life / 32",
    "pending_trigger_rows": "one unlinked pending-context row per record at stack length + 1 + position, its "
                            "subrole-35 edge before the generic Ward edges",
    "damage_range_row": "choose_effect_boolean uses the recipient's target columns. The Source reference is "
                        "followed by TargetObject for an object recipient. The number, minimum, maximum and "
                        "value columns carry split_at, minimum, maximum and upper_half. The hash uses "
                        "choose_combat_damage_range with recipient, split_at and upper_half",
    "land_type_mana_row": "activate_mana_ability with number 1, where an ordinary tap has 0; one Source, a "
                          "permanent now on the actor's own battlefield; mana_choice W, U, B, R or G, colorless "
                          "refused; canonical activate_land_type_mana_v1 with source and mana_choice, without the "
                          "number",
    "attack_target_row": "choose_target with remaining 1; the attacker as Attacker, in place of Source, and in the "
                         "source columns; an object target as TargetObject, the opponent as target only in the "
                         "target columns; canonical choose_attack_target with attacker and target, without "
                         "remaining",
    "exile_from_hand_cost_row": "choose_cost_target; Source then Candidate, a card in the actor's own hand; "
                                "remaining; every cost column zero; canonical cost_kind ExileFromHandV1",
    "copy_option_row": "choose_effect_option; Source then one Card reference to the copied donor; canonical "
                       "copy_of",
    "loyalty_x_row": "every row of the target menu of a loyalty ability with a cost of -X (choose_target, or "
                     "choose_effect_target with finish_effect_selection for up to N targets): number is the X already "
                     "chosen; canonical loyalty_x when it is above 0",
    "craft_material_cost_row": "choose_cost_target; Source then Candidate, a permanent the actor controls or a card "
                               "in the actor's own graveyard; remaining; every cost column zero; canonical "
                               "cost_kind ExileCraftMaterial",
    "return_permanent_row": "choose_optional_cost_which after the decline; no reference; every choice column zero; "
                            "canonical choice ReturnPermanent",
    "creature_choice_row": "choose_effect_option; number is what the option answers, canonical answer when it is "
                           "above 0: 0 declines or stops; Tranquil Frillback, how often {G} is paid; Zoraline, "
                           "Cosmos Caller, 1 pays {W}{B} and 2 life; Glissa Sunslayer, the kind of the removed "
                           "counter, counted from 1 in the order plus1_plus1, minus1_minus1, minus0_minus1, stun, "
                           "lore, oil, lifelink, time, finality, charge, net, loyalty. Assimilation Aegis: number "
                           "0, Source then one Card reference to the exiled card the option copies; canonical "
                           "copy_of",
    "copy_entry_library": "a Tinker entrant the chooser does not know is its one-card decision-local library",
}


def feature_contract_fingerprint() -> str:
    return _digest({
        "registry_version": FEATURE_REGISTRY_VERSION,
        "predecessor_contract": predecessor.feature_contract_fingerprint(),
        "observation": "FlatV8 of the relaxed observation plus extensions.flat_v9",
        "transport_metadata": {
            "projection.surface_context.engine_priority_version": "optional integer 1, excluded from tensors",
        },
        "relaxed": ["projection.creatures_attacked_this_turn", "projection.poison_counters",
                    "projection.ninja_emblems", "projection.restricted_mana", "projection.public_shroud",
                    "projection.turn_schedule",
                    "card.counters.charge", "card.creature_upgrade",
                    "card.characteristics.effective_identity",
                    "card.counters.oil, read only through effective power and toughness",
                    "card.characteristics.legend_rules that only say toxic 1, which keyword_toxic carries",
                    "exile_play_permission.without_mana_cost",
                    "exile_play_permission.expiry until_holders_next_end_step",
                    "engine_context.planeswalkers", "engine_context.pending_activation.granted_ability",
                    "stack[].granted_ability",
                    "turn and goad expiry read as the schedule occurrence"],
        "extension": {"cards": ["stable", "keywords", "planeswalker", "loyalty", "entered_turns_ago",
                                "plotted_turns_ago"],
                      "creatures_attacked_this_turn": "count",
                      "granted_abilities_v1": ["stack_index", "host", "donor", "printed_ability_ordinal"],
                      "hand_rule": f"{HAND_RULE_BY_NAME} in a game that keeps hands by name, else absent; read by this "
                                   "reference, no tensor input",
                      "history": ["turn_sequence", "turns_begun", "consecutive_turn", "attacked",
                                  "creature_died", "lost_life", "tutor"]},
        "history": {
            "turn_sequence": "actual turns begun, the current one included; extra and consecutive turns count",
            "stamps": "exact turn of each battlefield entry and plot; a zone change is a new incarnation",
            "tutor": "identity-free marker of a tutor's public top placement, moved only by public library notes",
            "bounds": {"age": AGE_BOUND, "turn_sequence": TURN_SEQUENCE_BOUND, "turns_begun": TURNS_BEGUN_BOUND},
        },
        "object_columns": list(OBJECT_COLUMNS),
        "state_columns": list(STATE_COLUMNS),
        "granted_abilities_v1": {
            "context": "pending then stack order; captured host and donor plus printed ordinal",
            "canonical_ref": ["card_db_id", "actor_owns", "actor_controls", "zone", "live_public_position_or_null"],
            "digest": "SHA-512 features in the flat-v9-granted-abilities-v1 namespace",
            "action": "existing native activate_ability core with donor card reference and ordinal in number",
        },
        "ninja_emblems": "absent or null means zero; otherwise two u16 counts, actor first, scaled by 10 without clamping",
        "recorded_with_the_run": "which hand rule its games have, whether the state digest and the action digest are "
                                 "left out, and the card list. This format holds none of them",
        "hand_rule": "a public place can show a card in the opponent's hand: an ability on the stack, the effect in "
                     "progress, a paid cost. Card by card, the place names that known card's row, if there is one. By "
                     "name, the actor knows the name and never which copy it is, so the place has a row of its own "
                     "and names no known hand card",
        "row_order": "rows stand in the order of the legal actions. In the target menus of three rules this order "
                     "follows the engine's object numbers: a creature you control, another artifact or creature, and "
                     "another creature or planeswalker. Cards get these numbers after the shuffle, tokens and copies "
                     "when they are created, so a number names no card. The network scores each row by itself, so the "
                     "order carries nothing",
        "not_shown": {
            "activation_cost": "the objects chosen so far for an activation's cost, such as the creatures for Crew. "
                               "The menu no longer offers them, and no column, edge or digest names them",
            "escape_route": "while the route of a card with a printed Escape cost of a fixed number of cards is "
                            "chosen, the cost shown is the printed one, whatever other routes the menu offers",
        },
        "action_coverage": ACTION_COVERAGE_CONTRACT,
    })


def encoding_contract_fingerprint() -> str:
    return _digest({
        "encoding_version": ENCODING_CONTRACT_VERSION,
        "predecessor_encoding": predecessor.encoding_contract_fingerprint(),
        "dimensions": {"state": STATE_FEATURE_DIM, "object": OBJECT_FEATURE_DIM, "edge": EDGE_FEATURE_DIM,
                       "action": ACTION_FEATURE_DIM, "action_ref": ACTION_REF_FEATURE_DIM},
        "object_columns": {"first": PREDECESSOR_OBJECT_FEATURE_DIM, "names": list(OBJECT_COLUMNS),
                           "rows": "public battlefield, graveyard and exile cards; zeros elsewhere"},
        "state_columns": {"first": PREDECESSOR_STATE_FEATURE_DIM, "names": list(STATE_COLUMNS)},
        "scaling": "float64 value / scale, rounded once to float32",
        "action_coverage": ACTION_COVERAGE_ENCODING,
        "hands_by_name": "in a game by name, for a card in the opponent's hand: one detached pending_context row per "
                         "Stack or PendingEffect record and one detached paid_cost row per paid position, each its "
                         "own even for the same card, with the features, ordinals and edges of the other detached "
                         "rows; an action's Source equal to the PendingEffect record's source names that record's "
                         "row; known hand cards in the order of the card number as decimal text, then controller, "
                         "owner and zone; a detached stack target has ordinal 65536 * targeting index + slot",
        "other_tensors": "FlatV8 tensors of the relaxed observation bit for bit",
    })


def model_contract_fingerprint(schema: FeatureSchema) -> str:
    return _digest({"model_contract_version": MODEL_CONTRACT_VERSION,
                    "feature_schema": schema.__dict__})


def classification_registry() -> dict[str, str]:
    return predecessor.classification_registry()


def _seat_index(seat: Any) -> int:
    if seat == "p0":
        return 0
    if seat == "p1":
        return 1
    raise FeatureSchemaError("seat must be p0 or p1")


def _public_lists(observation: dict[str, Any]) -> list[list[dict[str, Any]]]:
    projection = observation["projection"]
    return [projection["battlefield"][0], projection["battlefield"][1],
            projection["graveyards"][0], projection["graveyards"][1], projection["exile"]]


def split_extension(observation: dict[str, Any]) -> tuple[dict[str, Any], dict[str, Any]]:
    """The observation without ``extensions.flat_v9``, and that extension."""
    if not isinstance(observation, dict) or not isinstance(observation.get("extensions"), dict):
        raise FeatureSchemaError("observation requires an extensions object")
    extensions = observation["extensions"]
    extension = extensions.get("flat_v9")
    required = {"cards", "creatures_attacked_this_turn", "history"}
    optional = {"granted_abilities_v1", "ward_life_payments", "interposed_effect_choice",
                "departed_hideaway_links", "copy_entry_choice", "hand_rule"}
    if (not isinstance(extension, dict) or not required <= set(extension)
            or set(extension) - required - optional):
        raise FeatureSchemaError("FlatV9 requires extensions.flat_v9 with cards, creatures_attacked_this_turn "
                                 "and history")
    if "hand_rule" in extension and extension["hand_rule"] != HAND_RULE_BY_NAME:
        raise FeatureSchemaError(f"flat_v9.hand_rule is {HAND_RULE_BY_NAME!r} or absent")
    _validate_history(extension["history"])
    if "ward_life_payments" in extension:
        _validate_ward_life_payments(extension["ward_life_payments"])
    if "interposed_effect_choice" in extension:
        _validate_marker_shape(extension["interposed_effect_choice"])
    if "departed_hideaway_links" in extension:
        _validate_hideaway_links_shape(extension["departed_hideaway_links"])
    if "copy_entry_choice" in extension:
        _validate_copy_entry_shape(extension["copy_entry_choice"])
    count = extension["creatures_attacked_this_turn"]
    if type(count) is not int or count < 0:
        raise FeatureSchemaError("flat_v9.creatures_attacked_this_turn must be a nonnegative integer")
    cards = extension["cards"]
    if not isinstance(cards, list):
        raise FeatureSchemaError("flat_v9.cards must be a list")
    for card in cards:
        if (not isinstance(card, dict)
                or set(card) != {"stable", "keywords", "planeswalker", "loyalty", "entered_turns_ago",
                                 "plotted_turns_ago"}
                or type(card["keywords"]) is not int or not 0 <= card["keywords"] < 1 << len(EXTRA_KEYWORDS)
                or type(card["planeswalker"]) is not bool
                or type(card["loyalty"]) is not int or card["loyalty"] < 0
                or not all(card[key] is None or (type(card[key]) is int and card[key] >= 0)
                           for key in ("entered_turns_ago", "plotted_turns_ago"))):
            raise FeatureSchemaError("flat_v9 card facts require stable, keywords, planeswalker, loyalty and "
                                     "turn ages")
    base = {**observation, "extensions": {k: v for k, v in extensions.items() if k != "flat_v9"}}
    expected = _observed_grants(base["projection"])
    if json.dumps(extension.get("granted_abilities_v1", []), sort_keys=True) != json.dumps(expected, sort_keys=True):
        raise FeatureSchemaError("FlatV9 granted ability records differ from the public context")
    return base, extension


def _validate_history(history: Any) -> None:
    keys = {"turn_sequence", "turns_begun", "consecutive_turn", "attacked", "creature_died", "lost_life", "tutor"}
    if not isinstance(history, dict) or set(history) != keys:
        raise FeatureSchemaError(f"flat_v9.history requires exactly {sorted(keys)}")

    def count(value: Any) -> bool:
        return type(value) is int and value >= 0

    def pair(value: Any, check) -> bool:
        return isinstance(value, list) and len(value) == 2 and all(check(item) for item in value)

    def flag(value: Any) -> bool:
        return type(value) is bool

    def tutor(value: Any) -> bool:
        return (isinstance(value, dict) and set(value) == {"status", "depth", "draws_since"}
                and value["status"] in ("none", "tracked", "drawn_or_removed", "invalidated")
                and count(value["depth"]) and count(value["draws_since"]))

    if not (count(history["turn_sequence"]) and pair(history["turns_begun"], count)
            and flag(history["consecutive_turn"]) and pair(history["attacked"], flag)
            and flag(history["creature_died"]) and pair(history["lost_life"], flag)
            and pair(history["tutor"], tutor)):
        raise FeatureSchemaError("flat_v9.history has an invalid value")


def sanitize_observation(observation: dict[str, Any],
                         hideaway_links: list[dict[str, Any]] | None = None) -> dict[str, Any]:
    """An owned copy with fields consumed or ignored by the native encoder
    cleared, and the departed hideaway links Rust exported dropped (C/R
    addendum v3 B40)."""
    observation = copy.deepcopy(observation)
    # The production Cube reset (London windows) plays Foundations combat,
    # and every observation then carries its public assignment view. No
    # native FlatV9 tensor reads it, so the reference drops it too.
    observation["projection"].pop("foundations_combat", None)
    if hideaway_links:
        _drop_departed_hideaway_links(observation, hideaway_links)
    projection = observation["projection"]
    surface = projection["surface_context"]
    if "engine_priority_version" in surface:
        version = surface.pop("engine_priority_version")
        if type(version) is not int or version != 1:
            raise FeatureSchemaError("engine_priority_version must be the integer 1")
    schedule = projection.get("turn_schedule")
    if schedule is not None:
        # Turn-keyed fields hold the occurrence under the schedule, and goads
        # expire at 0; without it they read against the turn.
        occurrence = schedule["occurrence"]
        projection["turn"] = occurrence
        for cards in _public_lists(observation):
            for card in cards:
                for goad in card["goaded_by"]:
                    if goad["expires_at_turn"] == 0:
                        goad["expires_at_turn"] = occurrence
    engine = projection["engine_context"]
    engine.pop("planeswalkers", None)
    # Encoded by V12's legend rows and member edges after its validation
    # (design v8 B12, B13); no FlatV8 reader or hash reads it.
    engine.pop("pending_legend_rule", None)
    if engine.get("pending_activation") is not None:
        engine["pending_activation"].pop("granted_ability", None)
        # Carried by the rows (_row_facts), as are the creature options.
        engine["pending_activation"].pop("loyalty_x", None)
        # The activation's chosen object costs (rl.rs
        # PendingActivationSemanticV2, e.g. the creatures tapped to Crew), an
        # empty list omitted. No native FlatV9 tensor reads them
        # (flat_policy_v2.rs build_globals), so they are checked and dropped
        # (mtg-kernel/mtg-kernel#1122).
        if "object_cost_chosen" in engine["pending_activation"]:
            chosen = engine["pending_activation"].pop("object_cost_chosen")
            if not isinstance(chosen, list):
                raise FeatureSchemaError("pending_activation.object_cost_chosen is a list of card references")
            for index, ref in enumerate(chosen):
                _validate_card_ref(ref, ("observation", "projection", "engine_context", "pending_activation",
                                         "object_cost_chosen", str(index)))
    if engine.get("pending_effect") is not None and engine["pending_effect"]["choice"] is not None:
        engine["pending_effect"]["choice"].pop("creature_options", None)
    for item in projection["stack"]:
        item.pop("granted_ability", None)
        # Encoded by V12's own StackTarget edges after validation (design v8
        # B19, B22); no FlatV8 reader sees one.
        item["targets"] = [target for target in item["targets"]
                           if not (isinstance(target, dict) and target.get("target_kind") == "stack_item")]
    for key in ("creatures_attacked_this_turn", "poison_counters", "ninja_emblems", "restricted_mana",
                "public_shroud", "turn_schedule"):
        projection.pop(key, None)
    for cards in _public_lists(observation):
        for card in cards:
            card["counters"].pop("charge", None)
            card["counters"].pop("oil", None)
            card.pop("creature_upgrade", None)
            card["characteristics"].pop("effective_identity", None)
            if card["characteristics"].get("legend_rules") == TOXIC_KEYWORD_ONLY:
                del card["characteristics"]["legend_rules"]
    for permission in projection["exile_play_permissions"]:
        permission.pop("without_mana_cost", None)
        if permission["expiry"] == {"expiry_kind": "until_holders_next_end_step"}:
            permission["expiry"] = {"expiry_kind": "end_of_turn"}
    return observation


def _scaled(value: int, scale: float) -> float:
    return float(value) / scale


def _same_card(left: dict[str, Any], right: dict[str, Any]) -> bool:
    return (left["arena_id"], left["zone_change_count"]) == (right["arena_id"], right["zone_change_count"])


def _grant(value: Any) -> tuple[dict[str, Any], int]:
    if (not isinstance(value, list) or len(value) != 2
            or type(value[1]) is not int or not 0 <= value[1] <= 65535):
        raise FeatureSchemaError("granted ability requires a public donor and a u16 ordinal")
    donor, ordinal = value
    frozen_v4.CARD_STABLE_REF.validate(donor, ("granted_ability", "donor"))
    if donor["zone"] != "Exile":
        raise FeatureSchemaError("granted ability donor must be the captured exile incarnation")
    return donor, ordinal


def _observed_grants(projection: dict[str, Any]) -> list[dict[str, Any]]:
    grants = []
    pending = projection["engine_context"].get("pending_activation")
    if pending is not None and pending.get("granted_ability") is not None:
        donor, ordinal = _grant(pending["granted_ability"])
        host = pending.get("source")
        frozen_v4.CARD_STABLE_REF.validate(host, ("granted_ability", "host"))
        grants.append({"stack_index": None, "host": host, "donor": donor, "printed_ability_ordinal": ordinal})
    for item in projection["stack"]:
        if item.get("granted_ability") is None:
            continue
        donor, ordinal = _grant(item["granted_ability"])
        host, index = item["source"], item["stack_index"]
        frozen_v4.CARD_STABLE_REF.validate(host, ("granted_ability", "host"))
        if type(index) is not int or not 0 <= index <= 0xFFFF_FFFF:
            raise FeatureSchemaError("granted ability stack index must be a u32")
        grants.append({"stack_index": index, "host": host, "donor": donor, "printed_ability_ordinal": ordinal})
    return grants


def _public_incarnation(ref: dict[str, Any], observation: dict[str, Any]) -> list[Any]:
    p, actor = observation["projection"], observation["acting_player"]
    zone = ref["zone"]
    if zone == "Battlefield":
        cards = p["battlefield"][_seat_index(ref["controller"])]
    elif zone == "Graveyard":
        cards = p["graveyards"][_seat_index(ref["owner"])]
    elif zone == "Exile":
        cards = p["exile"]
    else:
        cards = []
    position = next((i for i, card in enumerate(cards)
                     if _same_card(card["stable"], ref)
                     and card["stable"]["card_db_id"] == ref["card_db_id"]
                     and card["stable"]["zone"] == zone), None)
    return [ref["card_db_id"], ref["owner"] == actor, ref["controller"] == actor, zone, position]


def _card_row(card: dict[str, Any], facts: dict[str, Any], observation: dict[str, Any]) -> list[float]:
    if facts["stable"] != card["stable"]:
        raise FeatureSchemaError("flat_v9 card facts differ from the observation's card")
    actor = observation["acting_player"]
    row = [0.0] * OBJECT_EXTRA_DIM
    row[0] = float(facts["planeswalker"])
    row[1] = _scaled(facts["loyalty"], 10.0)
    row[2] = _scaled(card["counters"].get("charge", 0), 10.0)
    for bit in range(len(EXTRA_KEYWORDS)):
        row[3 + bit] = float(facts["keywords"] >> bit & 1)
    for permission in observation["projection"]["exile_play_permissions"]:
        if not _same_card(permission["object"], card["stable"]):
            continue
        row[10 if permission["holder"] == actor else 11] = 1.0
        if permission.get("without_mana_cost", False):
            row[12] = 1.0
        if permission["expiry"].get("expiry_kind") == "until_holders_next_end_step":
            row[13] = 1.0
    identity = card["characteristics"].get("effective_identity")
    if identity is not None:
        row[14] = 1.0
        row[15] = _scaled(identity["mana_value"], 10.0)
        row[16] = float("Legendary" in identity["supertypes"])
        row[17] = _scaled(len(identity["names"]), 4.0)
    upgrade = card.get("creature_upgrade")
    if upgrade is not None:
        required = {"finality", "temporary_creature", "keyword_grants", "keyword_losses", "combat_impulse",
                    "haste_blockers_only"}
        if not isinstance(upgrade, dict) or not required <= set(upgrade):
            raise FeatureSchemaError(f"creature_upgrade requires {sorted(required)}")
        row[18] = 1.0
        row[19] = _scaled(upgrade["finality"], 10.0)
        row[20] = float(upgrade["temporary_creature"] is not None)
        row[21] = _scaled(len(upgrade["keyword_grants"]), 8.0)
        row[22] = _scaled(len(upgrade["keyword_losses"]), 8.0)
        row[23] = float(upgrade["combat_impulse"] is not None)
        row[24] = float(upgrade["haste_blockers_only"])
    zone = card["stable"]["zone"]
    expect_entry = zone == "Battlefield"
    expect_plot = zone == "Exile" and card.get("plotted_turn") is not None
    if (facts["entered_turns_ago"] is not None) != expect_entry or (facts["plotted_turns_ago"] is not None) != expect_plot:
        raise FeatureSchemaError("flat_v9 turn ages belong to battlefield entries and plotted exiled cards")
    for first, age in ((25, facts["entered_turns_ago"]), (29, facts["plotted_turns_ago"])):
        if age is not None:
            row[first] = 1.0
            row[first + 1] = float(age == 0)
            row[first + 2] = float(age == 1)
            row[first + 3] = _scaled(min(age, AGE_BOUND), float(AGE_BOUND))
    return row


def _restriction_name(restriction: Any) -> str:
    if isinstance(restriction, str):
        name = restriction
    elif isinstance(restriction, dict) and len(restriction) == 1:
        name = next(iter(restriction))
    else:
        raise FeatureSchemaError("restricted mana requires a restriction variant")
    if name not in RESTRICTION_CLASSES:
        raise FeatureSchemaError(f"unknown mana restriction {name}")
    return name


def columns(observation: dict[str, Any], extension: dict[str, Any]) -> tuple[list[tuple[dict[str, Any], list[float]]], list[float]]:
    """Each public card with its object columns, and the state columns, of
    the unsanitized observation (without ``extensions.flat_v9``)."""
    projection = observation["projection"]
    me = _seat_index(observation["acting_player"])
    relative = (me, 1 - me)
    cards = [card for cards in _public_lists(observation) for card in cards]
    if len(cards) != len(extension["cards"]):
        raise FeatureSchemaError("flat_v9 requires one card entry per public card")
    rows = [(card, _card_row(card, facts, observation)) for card, facts in zip(cards, extension["cards"])]

    state = [0.0] * STATE_EXTRA_DIM
    pools = projection.get("restricted_mana")
    if pools is not None:
        for order, seat in enumerate(relative):
            colors = [0] * 6
            classes = [0] * 4
            for unit in pools[seat]:
                colors[MANA_COLORS.index(unit["color"])] += 1
                classes[RESTRICTION_CLASSES[_restriction_name(unit["restriction"])]] += 1
            for color in range(6):
                state[order * 6 + color] = _scaled(colors[color], 10.0)
            for cls in range(4):
                state[12 + order * 4 + cls] = _scaled(classes[cls], 10.0)
    state[20] = _scaled(extension["creatures_attacked_this_turn"], 10.0)
    poison = projection.get("poison_counters")
    if poison is not None:
        state[21] = _scaled(poison[relative[0]], 10.0)
        state[22] = _scaled(poison[relative[1]], 10.0)
    emblems = projection.get("ninja_emblems")
    if emblems is not None:
        if (not isinstance(emblems, list) or len(emblems) != 2
                or any(type(count) is not int or not 0 <= count <= 65535 for count in emblems)):
            raise FeatureSchemaError("ninja_emblems requires exactly two u16 counts")
        state[51] = _scaled(emblems[relative[0]], 10.0)
        state[52] = _scaled(emblems[relative[1]], 10.0)
    shroud = projection.get("public_shroud")
    if shroud is not None:
        state[23] = float(shroud["players"][relative[0]])
        state[24] = float(shroud["players"][relative[1]])
    schedule = projection.get("turn_schedule")
    if schedule is not None:
        state[25] = float(schedule.get("current_extra") is not None)
        queued = [0, 0]
        for turn in schedule["queued_next_first"]:
            queued[int(_seat_index(turn["captured_controller"]) != me)] += 1
        state[26] = _scaled(queued[0], 4.0)
        state[27] = _scaled(queued[1], 4.0)
    history = extension["history"]
    state[28] = _scaled(min(history["turn_sequence"], TURN_SEQUENCE_BOUND), float(TURN_SEQUENCE_BOUND))
    for order, seat in enumerate(relative):
        state[29 + order] = _scaled(min(history["turns_begun"][seat], TURNS_BEGUN_BOUND), float(TURNS_BEGUN_BOUND))
        state[32 + order] = float(history["attacked"][seat])
        state[35 + order] = float(history["lost_life"][seat])
        tutor = history["tutor"][seat]
        first = 37 + order * 7
        status = {"none": 0, "drawn_or_removed": 3, "invalidated": 4}.get(tutor["status"])
        if status is None:
            status = 1 if tutor["depth"] == 0 else 2
        state[first + status] = 1.0
        state[first + 5] = _scaled(min(tutor["depth"], AGE_BOUND), float(AGE_BOUND))
        state[first + 6] = _scaled(min(tutor["draws_since"], AGE_BOUND), float(AGE_BOUND))
    state[31] = float(history["consecutive_turn"])
    state[34] = float(history["creature_died"])
    grants = extension.get("granted_abilities_v1", [])
    if grants:
        pending = grants[0]["stack_index"] is None
        state[53] = float(pending)
        state[54] = _scaled(len(grants) - int(pending), 128.0)
        canonical = [[item["stack_index"], _public_incarnation(item["host"], observation),
                      _public_incarnation(item["donor"], observation), item["printed_ability_ordinal"]]
                     for item in grants]
        state[55:] = frozen_v4._digest_features("flat-v9-granted-abilities-v1", canonical, GRANTED_ABILITY_HASH_DIM)
    return rows, state


def _schema_v12(schema: FeatureSchema) -> FeatureSchema:
    return replace(schema, version=FEATURE_SCHEMA_VERSION, registry_version=FEATURE_REGISTRY_VERSION,
                   contract_digest=feature_contract_fingerprint(),
                   encoding_digest=encoding_contract_fingerprint(),
                   state_dim=STATE_FEATURE_DIM, object_feature_dim=OBJECT_FEATURE_DIM)


def _legacy_action_menu(
    legal_actions: list[dict[str, Any]],
) -> tuple[list[dict[str, Any]], dict[int, tuple[dict[str, Any], int]]]:
    menu = legal_actions.copy()
    grants = {}
    for index, action in enumerate(menu):
        semantic = action["semantic"]
        if "granted_ability" not in semantic:
            continue
        if semantic.get("action_kind") != "activate_ability":
            raise FeatureSchemaError("granted_ability belongs to activate_ability")
        donor, ordinal = _grant(semantic["granted_ability"])
        ability = semantic.get("ability_index")
        if type(ability) is not int or not 1 <= ability <= 254:
            raise FeatureSchemaError("granted ability index is outside 1..254")
        menu[index] = {**action, "semantic": {k: v for k, v in semantic.items() if k != "granted_ability"}}
        grants[index] = donor, ordinal
    return menu, grants


def _restore_granted_actions(
    fields: dict[str, Any],
    menu: list[dict[str, Any]],
    grants: dict[int, tuple[dict[str, Any], int]],
    base: dict[str, Any],
    registry: Any,
) -> None:
    actor = base["acting_player"]
    context = frozen_v4._CanonicalContext(actor)
    # The legacy encoder has already validated the action menu and source
    # references. Add each donor immediately after its host's source row.
    action_rows = fields["action_features"]
    ref_features = fields["action_ref_features"]
    ref_cards = fields["action_ref_card_ids"]
    ref_nodes = fields["action_ref_node_indices"]
    ref_actions = fields["action_ref_action_indices"].tolist()
    rows, cards, nodes, actions = [], [], [], []
    seen = set()
    for row, index in enumerate(ref_actions):
        rows.append(ref_features[row])
        cards.append(int(ref_cards[row]))
        nodes.append(int(ref_nodes[row]))
        actions.append(index)
        if index not in grants:
            continue
        if index in seen:
            raise FeatureSchemaError("inherited granted action must have just its source reference")
        seen.add(index)
        donor, ordinal = grants[index]
        donor_row, token = frozen_v4._action_ref_row("card", 0, donor, actor, 0)
        rows.append(ref_features.new_tensor(donor_row))
        cards.append(token)
        nodes.append(registry.resolve(donor))
        actions.append(index)
        canonical = frozen_v4._canonical_model_value(
            menu[index], frozen_v4.LEGAL_ACTION_SPEC, ("legal_action",), context,
        )
        canonical["semantic"]["granted_ability"] = [
            frozen_v4._canonical_model_value(donor, frozen_v4.CARD_STABLE_REF, ("donor",), context),
            ordinal,
        ]
        action_rows[index, 66] = _scaled(ordinal, 16.0)
        end = frozen_v4.ACTION_FEATURE_DIM
        action_rows[index, end - frozen_v4.ACTION_HASH_DIM:end] = action_rows.new_tensor(
            frozen_v4._digest_features("legal-action", canonical, frozen_v4.ACTION_HASH_DIM),
        )
    if seen != grants.keys():
        raise FeatureSchemaError("granted action is missing its source reference")
    fields["action_ref_features"] = torch.stack(rows)
    fields["action_ref_card_ids"] = ref_cards.new_tensor(cards)
    fields["action_ref_node_indices"] = ref_nodes.new_tensor(nodes)
    fields["action_ref_action_indices"] = fields["action_ref_action_indices"].new_tensor(actions)


def encode_decision(observation: dict[str, Any], legal_actions: list[dict[str, Any]]) -> EncodedDecision:
    staged = any(isinstance(action, dict) and isinstance(action.get("semantic"), dict)
                 and action["semantic"].get("action_kind") == STAGED_NEXT for action in legal_actions)
    if staged:
        return _encode_staged_v13(observation, legal_actions)
    return _encode_unstaged(observation, legal_actions)


def _encode_unstaged(observation: dict[str, Any], legal_actions: list[dict[str, Any]]) -> EncodedDecision:
    return _encode_unstaged_nodes(observation, legal_actions)[0]


def _encode_unstaged_nodes(observation: dict[str, Any], legal_actions: list[dict[str, Any]],
                           ) -> tuple[EncodedDecision, Any, _NodesV12]:
    """``_encode_unstaged`` with the node registry and the final nodes."""
    raw, extension = split_extension(observation)
    # C/R addendum v3 B42-B43: the actor's face-down grants, then the
    # inherited copy target's live controller, both decided on the raw
    # observation; the grants then extend across each incarnation.
    face_down_grants = raw.pop("known_face_down_cards", [])
    _validate_face_down_grants(raw, face_down_grants)
    controller = _inherited_live_controller(raw)
    if controller is not None:
        raw = copy.deepcopy(raw)
        raw["projection"]["engine_context"]["pending_spell_copy"]["inherited_target"]["object"]["controller"] = (
            controller)
    face_down = _extended_face_down_grants(raw, face_down_grants)
    rows, state = columns(raw, extension)
    admission = _admission(raw, extension, legal_actions,
                           extends_face_down_grants=len(face_down) > len(face_down_grants))
    admission = replace(admission, inherited_rewrite=controller is not None)
    relaxed = sanitize_observation(raw, extension.get("departed_hideaway_links"))
    public_menu, grants = _legacy_action_menu(legal_actions)
    # B42: every reference to a granted incarnation carries the real card, in
    # the observation and the menu alike, as the native private key gives a
    # looker's rows, tokens and canonical forms.
    relaxed = _with_granted_cards(relaxed, face_down)
    menu = _with_granted_cards(public_menu, face_down)
    encoded, registry, base, nodes = _encode_flat_v8(
        relaxed, raw, extension, menu, admission, public_menu, face_down)
    nodes = replace(nodes, grants=face_down)
    objects = encoded.object_features
    extra = torch.zeros((objects.shape[0], OBJECT_EXTRA_DIM), dtype=torch.float32)
    if rows and base is None:
        raise FeatureSchemaError("a pregame decision has no public cards")
    if base is not None and rows:
        seen: set[int] = set()
        for card, row in rows:
            node = registry.resolve(_with_granted_cards(card["stable"], face_down))
            if node in seen or not 0 <= node < objects.shape[0]:
                raise FeatureSchemaError("each public card has its own object node")
            seen.add(node)
            extra[node] = torch.tensor(row, dtype=torch.float32)
    fields = {name: getattr(encoded, name) for name in encoded.__dataclass_fields__ if name != "schema"}
    if grants:
        if base is None:
            raise FeatureSchemaError("pregame decisions cannot carry a granted ability")
        _restore_granted_actions(fields, menu, grants, base, registry)
    fields["object_features"] = torch.cat([objects, extra], dim=1)
    fields["state"] = torch.cat([encoded.state, torch.tensor(state, dtype=torch.float32)])
    if base is None and "ward_life_payments" in extension:
        raise FeatureSchemaError("a pregame decision has no life Ward")
    return EncodedDecision(schema=_schema_v12(encoded.schema), **fields), registry, nodes


# ---------------------------------------------------------------------------
# FlatV9 action coverage (design ``FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md``)
#
# V12 encodes an in-game decision with its own copy of the FlatV4
# validator (B26) and decision contract (B27), then the unchanged FlatV4
# tensor builders, then FlatV7's and FlatV8's additions, so the decisions the
# frozen chain refuses for a validator reason alone can encode:
#
# - I: an interposed effect menu proven by Rust's marker (B23-B25), with no
#   new rows;
# - L: legend keep-one rows and member edges (B10-B13);
# - W: life-payment Ward edges, subroles 38 and 39 (B8, B9);
# - P: Rust's existing rows the frozen reference lacks (B29-B33), and the
#   rows of issue 1606, which every earlier contract refuses;
# - every decision: the producer's PendingTrigger{p} history records (B6,
#   B22), as features_v13.py encodes them.
#
# Every other decision's tensors equal the frozen chain's bit for bit.
# ---------------------------------------------------------------------------

LEGEND_ACTION_KIND = "choose_legend_permanent"
ATTACK_TARGET_ACTION_KIND = "choose_attack_target"
DAMAGE_RANGE_ACTION_KIND = "choose_combat_damage_range"
LAND_TYPE_MANA_ACTION_KIND = "activate_land_type_mana_v1"
EXILE_FROM_HAND_COST_KIND = "ExileFromHandV1"
EXILE_CRAFT_MATERIAL_COST_KIND = "ExileCraftMaterial"
RETURN_PERMANENT_CHOICE = "ReturnPermanent"
# ``legend_rules`` of a permanent that only has the keyword toxic 1. Each of
# Skrelv's grants also names a color.
TOXIC_KEYWORD_ONLY = {"toxic": 1, "hexproof_color_mask": 0, "cant_be_blocked_by_color_mask": 0,
                      "protection_from_werewolves": False}
# Rust's ``CounterKindV1::ALL``. The kinds that only its build with the
# December 2026 fixtures adds have no name here, so they are refused.
COUNTER_KINDS = ("PlusOne", "MinusOne", "MinusToughness", "Stun", "Lore", "Oil", "Lifelink", "Time", "Finality",
                 "Charge", "Net", "Loyalty")
SUBROLE_WARD_LIFE_PENDING = 38
SUBROLE_WARD_LIFE_QUEUED = 39
SUBROLE_LEGEND_MEMBER = 41
INTERPOSED_ISSUERS = ("miracle", "painter", "multiversal_passage_type", "entry_life_payment", "mox_diamond",
                      "phantasmal_image_copy", "superior_spider_man_copy", "vivi_ornitier")
_TRIGGER_TARGET_KINDS = ("choose_target", "finish_target_selection")
_LOYALTY_X_KINDS = ("choose_target", "choose_effect_target", "finish_effect_selection")
_EFFECT_ACTION_KINDS = ("choose_effect_option", "choose_effect_target", "finish_effect_selection",
                        "choose_effect_color", "choose_effect_number", "choose_effect_boolean")


@dataclass(frozen=True)
class _AdmissionV12:
    """Which enumerated exceptions of V12's validator copy apply to one
    decision (design v8 B26). Exceptions (d), Hand-zone triggered sources, and
    (f), PendingTrigger{p} records, apply to every decision."""

    marker: dict[str, Any] | None = None
    """(a) The B24 interposed marker."""
    legend: list[dict[str, Any]] | None = None
    """(b) The validated pending legend groups (B13), members in public order."""
    legend_current: int = 0
    stack_targets: bool = False
    """(e) A decision A4 admits for S."""
    trigger_targets: bool = False
    """Ruling B-F: the first pending trigger's own target menu."""
    search_tie: bool = False
    """B20's tie rule for a search the base refuses on stack or observation
    evidence (``flat_policy_v6.rs`` ``search_tie_rule_active_v1``)."""
    inherited_rewrite: bool = False
    """(g) C/R addendum v3 B43 gave the inherited copy target its live
    controller on the raw observation."""
    copy_entry: dict[str, Any] | None = None
    """(j) C/R addendum v3 B39: the copy-entry marker of a checkpoint Rust
    admits (B38)."""
    return_permanent: bool = False
    """(l) Issue 1606: the menu of an optional cost to return a permanent."""


def _relative(seat: str, actor: str) -> str:
    return frozen_v4._relative_seat(seat, actor)


def _canonical_card(ref: dict[str, Any], actor: str) -> dict[str, Any]:
    """Rust's canonical card reference (``canonical_card_ref_v1``)."""
    return {"card_db_id": ref["card_db_id"], "controller": _relative(ref["controller"], actor),
            "owner": _relative(ref["owner"], actor), "zone": ref["zone"]}


def _validate_card_ref(ref: Any, path: tuple[str, ...]) -> None:
    frozen_v4.CARD_STABLE_REF.validate(ref, path)


# -- Extension records ---------------------------------------------------------


def _validate_ward_life_payments(value: Any) -> None:
    """``flat_v9.ward_life_payments`` (B6, B8): the V8 observation's records."""
    def payment(record: Any) -> bool:
        return (isinstance(record, dict) and set(record) == {"targeting_stack_index", "payer", "life"}
                and type(record["targeting_stack_index"]) is int and 0 <= record["targeting_stack_index"] <= frozen_v4.U32
                and record["payer"] in frozen_v4.SEATS
                and type(record["life"]) is int and 1 <= record["life"] <= 255)

    if (not isinstance(value, dict) or set(value) != {"pending", "queued"}
            or not (value["pending"] is None or payment(value["pending"]))
            or not isinstance(value["queued"], list)
            or not all(isinstance(queued, dict) and set(queued) == {"stack_index", "payment"}
                       and type(queued["stack_index"]) is int and 0 <= queued["stack_index"] <= frozen_v4.U32
                       and payment(queued["payment"]) for queued in value["queued"])):
        raise FeatureSchemaError("flat_v9.ward_life_payments requires the V8 pending and queued life Ward records")
    if value["pending"] is None and not value["queued"]:
        raise FeatureSchemaError("flat_v9.ward_life_payments appears only with a life Ward")


def _validate_marker_shape(marker: Any) -> None:
    """``flat_v9.interposed_effect_choice`` (B24), structurally."""
    if (not isinstance(marker, dict) or set(marker) != {"issuer", "source", "option_count", "evidence"}
            or marker["issuer"] not in INTERPOSED_ISSUERS
            or type(marker["option_count"]) is not int or not 1 <= marker["option_count"] <= frozen_v4.U16
            or not isinstance(marker["evidence"], dict)
            or not set(marker["evidence"]) <= {"fee", "cards", "colors", "combinations"}):
        raise FeatureSchemaError("flat_v9.interposed_effect_choice requires issuer, source, option_count and evidence")
    _validate_card_ref(marker["source"], ("observation", "extensions", "flat_v9", "interposed_effect_choice", "source"))
    evidence = marker["evidence"]
    if "fee" in evidence and (type(evidence["fee"]) is not int or not 0 <= evidence["fee"] <= 255):
        raise FeatureSchemaError("interposed evidence fee must be a u8")
    if "cards" in evidence:
        # Rust omits an empty list (serde skip_serializing_if); an explicit
        # one reads the same.
        if not isinstance(evidence["cards"], list):
            raise FeatureSchemaError("interposed evidence cards must be a list")
        for card in evidence["cards"]:
            _validate_card_ref(card, ("observation", "extensions", "flat_v9", "interposed_effect_choice", "cards"))
    if "colors" in evidence and (not isinstance(evidence["colors"], list) or len(evidence["colors"]) != 2
                                 or any(color not in MANA_COLORS for color in evidence["colors"])):
        raise FeatureSchemaError("interposed evidence colors must be two mana colors")
    if "combinations" in evidence and (
            not isinstance(evidence["combinations"], list) or not evidence["combinations"]
            or not all(isinstance(item, dict) and set(item) == {"first_count", "second_count"}
                       and all(type(item[key]) is int and 0 <= item[key] <= frozen_v4.U16 for key in item)
                       for item in evidence["combinations"])):
        raise FeatureSchemaError("interposed evidence combinations must be first and second counts")


# -- L: the pending legend rule (B13) -------------------------------------------


def _legend_groups(observation: dict[str, Any], legend: Any) -> tuple[list[dict[str, Any]], int]:
    """The validated pending legend groups, each with its members in public
    order (each member's position in its controller's battlefield list), and
    the index of the group being decided."""
    projection = observation["projection"]
    if not isinstance(legend, list) or not legend:
        raise FeatureSchemaError("pending_legend_rule must be a nonempty list of groups")
    groups: list[dict[str, Any]] = []
    seen: set[tuple[int, int]] = set()
    for index, group in enumerate(legend):
        path = ("observation", "projection", "engine_context", "pending_legend_rule", str(index))
        if (not isinstance(group, dict) or set(group) != {"controller", "candidates", "kept"}
                or group["controller"] not in frozen_v4.SEATS or not isinstance(group["candidates"], list)
                or len(group["candidates"]) < 2):
            raise FeatureSchemaError("a pending legend group requires its controller, candidates and kept member")
        controller = group["controller"]
        battlefield = [card["stable"] for card in projection["battlefield"][frozen_v4.SEATS.index(controller)]]
        ranked = []
        for ref in group["candidates"]:
            _validate_card_ref(ref, path + ("candidates",))
            key = frozen_v4._stable_key(ref)
            if (ref["controller"] != controller or ref["zone"] != "Battlefield" or ref not in battlefield
                    or key in seen):
                raise FeatureSchemaError("a legend group member must be a distinct own battlefield permanent")
            seen.add(key)
            ranked.append((battlefield.index(ref), ref))
        kept = group["kept"]
        if kept is not None:
            _validate_card_ref(kept, path + ("kept",))
            if kept not in group["candidates"]:
                raise FeatureSchemaError("a legend group keeps one of its own members")
        ranked.sort(key=lambda item: item[0])
        # Each member's public rank: its position in its controller's
        # battlefield list (B10), in public order.
        groups.append({"controller": controller, "candidates": group["candidates"],
                       "members": [ref for _, ref in ranked], "ranks": [rank for rank, _ in ranked],
                       "kept": kept})
    current = 0
    while current < len(groups) and groups[current]["kept"] is not None:
        current += 1
    if current == len(groups) or any(group["kept"] is not None for group in groups[current:]):
        raise FeatureSchemaError("decided legend groups must be a strict prefix")
    return groups, current


def _validate_legend_menu(observation: dict[str, Any], actions: list[dict[str, Any]],
                          admission: _AdmissionV12) -> None:
    """B10, B13: one row per member of the group being decided, in public order."""
    group = admission.legend[admission.legend_current]
    actor = observation["acting_player"]
    if actor != group["controller"] or len(actions) != len(group["members"]):
        raise FeatureSchemaError("a legend menu keeps one member of the actor's current group")
    for action, member in zip(actions, group["members"]):
        semantic = action["semantic"]
        if (set(semantic) != {"action_kind", "actor", "candidates", "keep"} or semantic["actor"] != actor
                or semantic["candidates"] != group["candidates"] or semantic["keep"] != member):
            raise FeatureSchemaError("legend rows must keep each current member in public order")


# -- P and IR: face-down grants and inherited targets (C/R addendum v3 B42-B44) ----

FACE_DOWN_SENTINEL_IDS = frozenset({417, 418})
STACK_TARGET_CARD_ERROR = ("a stack target's action object and its source row carry different cards "
                           "(native InvalidReference)")
PENDING_EFFECT_SOURCE_CARD_ERROR = ("a pending effect's action source and its record row carry different cards "
                                    "(native InvalidReference)")
CARD_REF_KEYS = frozenset({"arena_id", "card_db_id", "owner", "controller", "zone", "zone_change_count"})
"""Face-down creature and Face-down card: the cards a face-down object's
public reference shows (pinned by the Rust fixture)."""


# B42's registered card ids: build.rs concatenates data/cards_v1.json,
# data/standard/magezero_v1/cards_v1.json and data/eternal_v1/cards_v1.json
# for eternal-fixtures and gives each card its zero-based index in the
# resulting CARD_DEFS array. The package carries the count, so an installed
# copy reads no repository data (round 7, finding 3);
# test_registered_card_count_matches_the_catalogs keeps it equal to them.
CUBE_CARD_COUNT = 1701


def _validate_face_down_grants(observation: dict[str, Any], grants: Any) -> None:
    """B42: the native actor-specific grant is the authority (looker bits are
    never cleared), so Python checks only its binding: each grant names the
    exact live reference of one face-down public object, at most once, with
    a real card id."""
    if not isinstance(grants, list):
        raise FeatureSchemaError("known_face_down_cards is a list")
    projection = observation["projection"]
    live = [card["stable"] for cards in projection["battlefield"] + projection["graveyards"] + [projection["exile"]]
            for card in cards if card["stable"]["card_db_id"] in FACE_DOWN_SENTINEL_IDS]
    seen: list[dict[str, Any]] = []
    for grant in grants:
        if (not isinstance(grant, dict) or set(grant) != {"object", "card_db_id", "card_name"}
                or type(grant["card_db_id"]) is not int or not 0 <= grant["card_db_id"] < CUBE_CARD_COUNT
                or grant["card_db_id"] in FACE_DOWN_SENTINEL_IDS or not isinstance(grant["card_name"], str)):
            raise FeatureSchemaError("a face-down grant names its object and a real card")
        _validate_card_ref(grant["object"], ("known_face_down_cards", "object"))
        if live.count(grant["object"]) != 1 or grant["object"] in seen:
            raise FeatureSchemaError("a face-down grant names one live face-down object, once")
        seen.append(grant["object"])


def _inherited_live_controller(observation: dict[str, Any]) -> str | None:
    """B43 on the raw observation: the live controller a pending spell copy's
    inherited target takes, when the raw inherited target equals the parent's
    stack target and, past the payment stage, the copy's; the chooser is the
    incarnation's live controller; and nothing but those targets carries the
    old-controller reference. None otherwise, or when nothing changes."""
    projection = observation["projection"]
    pending = projection["engine_context"]["pending_spell_copy"]
    if pending is None or pending["inherited_target"]["target_kind"] != "object":
        return None
    inherited = pending["inherited_target"]["object"]

    def spell_targets(source: dict[str, Any] | None) -> list[Any] | None:
        if source is None:
            return None
        for item in projection["stack"]:
            if (item["stack_item_kind"] == "spell"
                    and frozen_v4._stable_key(item["source"]) == frozen_v4._stable_key(source)):
                return item["targets"]
        return None

    if spell_targets(pending["parent"]) != [pending["inherited_target"]]:
        return None
    target_references = 2
    if pending["stage"] != "payment":
        if spell_targets(pending["copy"]) != [pending["inherited_target"]]:
            return None
        target_references += 1
    live = next((card["stable"] for cards in projection["battlefield"] for card in cards
                 if frozen_v4._stable_key(card["stable"]) == frozen_v4._stable_key(inherited)), None)
    if live is None or live["controller"] == inherited["controller"] or pending["player"] != live["controller"]:
        return None
    exact = sum(1 for ref in frozen_v4._iter_card_refs(observation) if ref == inherited)
    return live["controller"] if exact == target_references else None


def _extended_face_down_grants(observation: dict[str, Any],
                               grants: list[dict[str, Any]]) -> list[tuple[dict[str, Any], int]]:
    """B43: each grant, then every other reference of its incarnation in the
    observation (same arena id and zone change count), each with the grant's
    card. Returns (reference, card) pairs."""
    pairs = [(grant["object"], grant["card_db_id"]) for grant in grants]
    references = list(frozen_v4._iter_card_refs(observation))
    for grant in grants:
        key = frozen_v4._stable_key(grant["object"])
        for ref in references:
            if (frozen_v4._stable_key(ref) == key and ref != grant["object"]
                    and all(ref != known for known, _ in pairs)):
                pairs.append((copy.deepcopy(ref), grant["card_db_id"]))
    return pairs


def _with_granted_cards(value: Any, pairs: list[tuple[dict[str, Any], int]]) -> Any:
    """B42: a copy of ``value`` in which every card reference equal to a
    granted (or extended) one carries the granted card, as the native private
    key gives a looker's rows and canonical forms (``flat_policy_v2.rs``
    ``private_key``, ``native_flat_tensorizer_v2.rs``
    ``canonical_stable_ref_v2``)."""
    if not pairs:
        return value

    def walk(node: Any) -> Any:
        if isinstance(node, dict):
            if set(node) == CARD_REF_KEYS:
                for ref, card in pairs:
                    if node == ref:
                        return {**node, "card_db_id": card}
                return node
            return {key: walk(child) for key, child in node.items()}
        if isinstance(node, list):
            return [walk(child) for child in node]
        return node

    return walk(value)


class _InheritedTargetRegistry(frozen_v4._NodeRegistry):
    """B44 (h): an inherited copy target whose exact reference, controller
    included, is a historical record's source resolves through that record's
    own row (``resolve_historical_source_v7``), as Rust's exact lookup does
    (``flat_policy_v2.rs`` ``resolve_reference``). The record's row differs
    from the live one only when the controller does."""
    def resolve_context_ref_node(self, ref: dict[str, Any], group: str, order: int, source_kind: str,
                                 path: tuple[str, ...]) -> int:
        if path == ("pending_spell_copy", "inherited_target", "object"):
            node = self._historical_source_nodes_v7.get(frozen_v4._historical_source_key_v7(ref))
            if node is not None:
                return node
        return super().resolve_context_ref_node(ref, group, order, source_kind, path)


# V7's frozen object builder constructs its registry internally. Give the
# V12 variant its own constructor binding, with a fresh registry on each call.
_objects_with_inherited_target = FunctionType(
    frozen_v4._objects.__code__, {**frozen_v4._objects.__globals__, "_NodeRegistry": _InheritedTargetRegistry},
)


# -- Hands kept by name (issue 1400) -------------------------------------------------
#
# Such a game knows that the opponent holds a card of some name, never which
# copy. An ability that was used from the opponent's hand, or a paid cost that is
# in that hand, must not point at a known hand card either. So Rust gives each
# such place a row of its own (``flat_policy_v2.rs``, ``is_unlinked_hand_source``):
# every nonspell stack entry, the source of the effect in progress, and every
# paid cost. No other reference finds these rows. Their features, groups and
# order numbers are those of the frozen detached rows, and the edges keep their
# roles and order.


class _ShownHandCard(dict):
    """A reference to a card from the opponent's hand, with the place that shows
    it: a stack entry, the effect in progress, or one paid cost."""

    def __init__(self, ref: dict[str, Any], *place: Any) -> None:
        super().__init__(ref)
        self.place = place


class _ByNameRegistry(_InheritedTargetRegistry):
    """One row for each place, found again by its place alone."""

    def __post_init__(self) -> None:
        super().__post_init__()
        self._node_by_place: dict[tuple[Any, ...], int] = {}

    def _own_row(self, ref: _ShownHandCard, group: str, source_kind: str, order: int) -> int:
        row, token = frozen_v4._card_public_features(
            frozen_v4._blank_public_from_ref(ref, source_kind), self.actor, order, source_kind, self.current_turn)
        node = len(self.rows)
        self.rows.append(row)
        self.tokens.append(token)
        self.groups.append(frozen_v4._group_id(group))
        self.node_ids.append(node)
        self._node_by_place[ref.place] = node
        return node

    def add_historical_ref_node(self, ref: dict[str, Any], order: int) -> int:
        if isinstance(ref, _ShownHandCard):
            return self._own_row(ref, "paid_cost", "paid_cost", order)
        return super().add_historical_ref_node(ref, order)

    def add_historical_source_v7(self, ref: dict[str, Any], order: int) -> int:
        if isinstance(ref, _ShownHandCard):
            return self._own_row(ref, "pending_context", "pending", order)
        return super().add_historical_source_v7(ref, order)

    def resolve(self, ref: dict[str, Any]) -> int:
        if isinstance(ref, _ShownHandCard):
            if ref.place not in self._node_by_place:
                raise FeatureSchemaError("source lacks its exact declared historical context")
            return self._node_by_place[ref.place]
        return super().resolve(ref)

    def resolve_historical_source_v7(self, ref: dict[str, Any]) -> int:
        return self.resolve(ref) if isinstance(ref, _ShownHandCard) else super().resolve_historical_source_v7(ref)


_objects_by_name = FunctionType(
    frozen_v4._objects.__code__, {**frozen_v4._objects.__globals__, "_NodeRegistry": _ByNameRegistry},
)


def _with_hands_by_name(base: dict[str, Any]) -> dict[str, Any]:
    """A copy of ``base`` in which every place with a row of its own holds a
    :class:`_ShownHandCard`. The known hands stand in Rust's order
    (``canonical_known_hand_cards``), which the frozen reference doesn't use."""
    actor = base["acting_player"]

    def shown(ref: dict[str, Any] | None, *place: Any) -> dict[str, Any] | None:
        hidden = ref is not None and ref["zone"] == "Hand" and ref["owner"] != actor
        return _ShownHandCard(ref, *place) if hidden else ref

    def context(record: dict[str, Any]) -> dict[str, Any]:
        at = record["context"]
        if at["kind"] == "pending_trigger":  # Its row is its own under both rules.
            return record
        return {**record, "source": shown(record["source"], at["kind"], at.get("stack_index"))}

    def known(card: dict[str, Any]) -> tuple[Any, ...]:
        stable = card["stable"]
        return str(stable["card_db_id"]), stable["controller"] == actor, stable["owner"] == actor, stable["zone"]

    projection = base["projection"]
    engine = projection["engine_context"]
    if engine["pending_effect"] is not None:
        effect = engine["pending_effect"]
        engine = {**engine, "pending_effect": {**effect, "source": shown(effect["source"], "pending_effect", None)}}
    stack = [{**item,
              "source": item["source"] if item["stack_item_kind"] == "spell" else shown(item["source"], "stack", index),
              "paid_cost_refs": [shown(ref, "paid_cost", index, position)
                                 for position, ref in enumerate(item["paid_cost_refs"])]}
             for index, item in enumerate(projection["stack"])]
    extensions = base["extensions"]
    return {**base,
            "known_hand_cards": [sorted(cards, key=known) for cards in base["known_hand_cards"]],
            "projection": {**projection, "stack": stack, "engine_context": engine},
            "extensions": {**extensions,
                           "historical_public_sources": [context(record) for record
                                                         in extensions["historical_public_sources"]]}}


def _with_effect_source_by_name(base: dict[str, Any], actions: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """The menu, in which a Source equal to the source of the effect in progress
    names that effect's row (``flat_action_v4.rs``,
    ``flat_visible_action_object_extension_aware_v4``). Every other reference to
    a card in the opponent's hand names a known hand card."""
    source = next((record["source"] for record in base["extensions"]["historical_public_sources"]
                   if record["context"]["kind"] == "pending_effect"), None)
    if not isinstance(source, _ShownHandCard):
        return actions
    return [{**action, "semantic": {**action["semantic"], "source": source}}
            if action["semantic"].get("source") == source else action for action in actions]


# -- R1: departed hideaway links (C/R addendum v3 B40) -----------------------------

# The face-down sentinel a hidden exiled card shows, and the hideaway producers
# a link may name: Shelldock Isle, and Collector's Cage (outside the Cube
# pool). The Rust fixture pins these card ids against the card definitions.
FACE_DOWN_CARD_ID = 418
HIDEAWAY_SOURCE_IDS = frozenset({1452, 420})


def _validate_hideaway_links_shape(links: Any) -> None:
    if not isinstance(links, list) or not links:
        raise FeatureSchemaError("flat_v9.departed_hideaway_links is a nonempty list when present")
    for link in links:
        if not isinstance(link, dict) or set(link) != {"object", "exiled_by"}:
            raise FeatureSchemaError("a departed hideaway link names its object and its exiler")
        _validate_card_ref(link["object"], ("departed_hideaway_links", "object"))
        _validate_card_ref(link["exiled_by"], ("departed_hideaway_links", "exiled_by"))


def _drop_departed_hideaway_links(observation: dict[str, Any], links: list[dict[str, Any]]) -> None:
    """B40: Rust checked each pair against the exiled card's own source
    record. Each must still have A2's shape (a face-down sentinel in exile,
    exiled by a hideaway card's battlefield incarnation), its exiler must be
    unresolved (no other reference in the observation names that
    incarnation), and it must equal exactly one ExiledBy relation, which is
    dropped."""
    relations = observation["projection"]["object_relations"]
    references: dict[tuple[int, int], int] = {}
    for ref in frozen_v4._iter_card_refs(observation):
        key = frozen_v4._stable_key(ref)
        references[key] = references.get(key, 0) + 1
    drop = []
    for link in links:
        card, exiler = link["object"], link["exiled_by"]
        if (card["zone"] != "Exile" or card["card_db_id"] != FACE_DOWN_CARD_ID
                or exiler["zone"] != "Battlefield" or exiler["card_db_id"] not in HIDEAWAY_SOURCE_IDS):
            raise FeatureSchemaError("a departed hideaway link names a face-down card exiled by a hideaway land")
        if references.get(frozen_v4._stable_key(exiler)) != 1:
            raise FeatureSchemaError("a departed hideaway link's exiler must be named by nothing else")
        relation = {"relation_kind": "exiled_by", "object": card, "exiled_by": exiler}
        matches = [index for index, item in enumerate(relations) if item == relation]
        if len(matches) != 1 or matches[0] in drop:
            raise FeatureSchemaError("a departed hideaway link equals exactly one ExiledBy relation")
        drop.append(matches[0])
    relations[:] = [item for index, item in enumerate(relations) if index not in drop]


# -- I: the interposed marker (B24, B25, B27) -------------------------------------


def _validate_interposed_menu(observation: dict[str, Any], actions: list[dict[str, Any]],
                              marker: dict[str, Any]) -> None:
    """The B25 binding: Rust remains the authority; Python checks that the
    marker, the rows and the visible evidence agree."""
    actor = observation["acting_player"]
    projection = observation["projection"]
    source = marker["source"]
    count = marker["option_count"]
    issuer = marker["issuer"]
    evidence = marker["evidence"]
    pending = projection["engine_context"]["pending_effect"]
    if pending is None or pending["source"] is None or frozen_v4._stable_key(pending["source"]) == frozen_v4._stable_key(source):
        raise FeatureSchemaError("an interposed menu requires a suspended effect of another source")
    if len(actions) != count:
        raise FeatureSchemaError("an interposed menu has one row per option")
    for index, action in enumerate(actions):
        semantic = action["semantic"]
        if (semantic["action_kind"] != "choose_effect_option" or semantic["actor"] != actor
                or semantic["source"] != source or semantic["option_index"] != index
                or semantic["option_count"] != count):
            raise FeatureSchemaError("interposed rows must be the generic numbered options of the marker's source")
    expected_fields = {"entry_life_payment": {"fee"}, "mox_diamond": {"cards"}, "phantasmal_image_copy": {"cards"},
                       "superior_spider_man_copy": {"cards"}, "vivi_ornitier": {"colors", "combinations"}}
    expected = expected_fields.get(issuer, set())
    if set(evidence) != expected and not ("cards" in expected and set(evidence) == expected - {"cards"}):
        raise FeatureSchemaError("interposed evidence does not match its issuer")
    if "cards" in expected:
        # Rust omits an empty card list: Mox Diamond with no land in hand,
        # or a copy menu with no candidate.
        evidence = {**evidence, "cards": evidence.get("cards", [])}
    seat = frozen_v4.SEATS.index(actor)
    battlefields = projection["battlefield"]
    own_battlefield = {frozen_v4._stable_key(card["stable"]): card for card in battlefields[seat]}
    own_hand = [card["stable"] for card in observation["own_hand"]]
    if issuer == "miracle":
        if count != 2 or source not in own_hand:
            raise FeatureSchemaError("a Miracle reveal is two options of a card in the actor's own hand")
        return
    if source["controller"] != actor:
        raise FeatureSchemaError("an interposed menu belongs to its source's controller")
    if issuer == "painter":
        card = own_battlefield.get(frozen_v4._stable_key(source))
        if count != 5 or card is None or card["stable"] != source or card["chosen_color"] is not None:
            raise FeatureSchemaError("Painter's color is five options of its own unchosen battlefield permanent")
    elif issuer == "multiversal_passage_type":
        if count != 5:
            raise FeatureSchemaError("Multiversal Passage's type is five options")
    elif issuer == "entry_life_payment":
        fee = evidence["fee"]
        card = own_battlefield.get(frozen_v4._stable_key(source))
        life = projection["life_totals"][seat]
        if (fee not in (2, 3) or count != (2 if life >= fee else 1) or card is None or card["stable"] != source
                or not card["characteristics"]["type_flags"]["land"]):
            raise FeatureSchemaError("an entry life payment is its own land's fee, payable or not")
    elif issuer == "mox_diamond":
        cards = evidence["cards"]
        if count != 1 + len(cards) or any(card not in own_hand for card in cards) or len(set(
                frozen_v4._stable_key(card) for card in cards)) != len(cards):
            raise FeatureSchemaError("Mox Diamond's options are its controller's hand lands")
    elif issuer == "phantasmal_image_copy":
        expected = [card["stable"] for seat_cards in battlefields for card in seat_cards
                    if card["characteristics"]["type_flags"]["creature"]
                    and frozen_v4._stable_key(card["stable"]) != frozen_v4._stable_key(source)]
        if count != 1 + len(evidence["cards"]) or evidence["cards"] != expected:
            raise FeatureSchemaError("Phantasmal Image's options are the other creature permanents, P0's first")
    elif issuer == "superior_spider_man_copy":
        expected = [card["stable"] for seat_cards in projection["graveyards"] for card in seat_cards
                    if card["characteristics"]["type_flags"]["creature"] and not card["is_token"]]
        if count != 1 + len(evidence["cards"]) or evidence["cards"] != expected:
            raise FeatureSchemaError("Superior Spider-Man's options are the nontoken creature cards in graveyards")
    elif issuer == "vivi_ornitier":
        combinations = evidence["combinations"]
        total = combinations[0]["first_count"] + combinations[0]["second_count"]
        seconds = [item["second_count"] for item in combinations]
        if (count != len(combinations) or evidence["colors"][0] == evidence["colors"][1]
                or any(item["first_count"] + item["second_count"] != total for item in combinations)
                or seconds != list(range(seconds[0], seconds[0] + len(seconds)))):
            raise FeatureSchemaError("Vivi Ornitier's options are consecutive splits of one amount")


# -- C: the copy-entry marker (C/R addendum v3 B38, B39) ---------------------------

COPY_ENTRY_STEPS = ("copy", "option")
COPY_ENTRY_MEANINGS = ("painter_color", "mox_diamond_discard")
PAINTER_COLORS = ["W", "U", "B", "R", "G"]
# The two donors whose copies ask an option in the Cube pool (pinned by the
# Rust fixture against the card definitions).
PAINTER_SERVANT_ID = 1010
MOX_DIAMOND_ID = 773


def _validate_copy_entry_shape(marker: Any) -> None:
    """``flat_v9.copy_entry_choice`` (B39), structurally."""
    path = ("observation", "extensions", "flat_v9", "copy_entry_choice")
    required = {"step", "producer_stack_index", "entrant", "actor"}
    copy_fields = {"candidates"}
    option_fields = {"option_count", "donor", "meaning", "colors", "cards"}
    if (not isinstance(marker, dict) or not required <= set(marker)
            or marker["step"] not in COPY_ENTRY_STEPS or marker["actor"] not in frozen_v4.SEATS
            or type(marker["producer_stack_index"]) is not int
            or not 0 <= marker["producer_stack_index"] <= frozen_v4.U32):
        raise FeatureSchemaError("flat_v9.copy_entry_choice requires its step, producer, entrant and actor")
    extra = set(marker) - required
    if marker["step"] == "copy":
        if not extra <= copy_fields:
            raise FeatureSchemaError("a copy step's marker carries only its candidates")
        candidates = marker.get("candidates", [])
        if not isinstance(candidates, list):
            raise FeatureSchemaError("copy-entry candidates must be a list")
        for ref in candidates:
            _validate_card_ref(ref, path + ("candidates",))
    else:
        if not extra <= option_fields or not {"option_count", "donor", "meaning"} <= extra:
            raise FeatureSchemaError("an option step's marker carries its option count, donor and meaning")
        if (type(marker["option_count"]) is not int or not 1 <= marker["option_count"] <= frozen_v4.U16
                or marker["meaning"] not in COPY_ENTRY_MEANINGS):
            raise FeatureSchemaError("an option step's marker has a positive option count and a known meaning")
        _validate_card_ref(marker["donor"], path + ("donor",))
        if "colors" in marker and (not isinstance(marker["colors"], list)
                                   or any(color not in MANA_COLORS for color in marker["colors"])):
            raise FeatureSchemaError("copy-entry colors must be mana colors")
        if "cards" in marker:
            if not isinstance(marker["cards"], list):
                raise FeatureSchemaError("copy-entry cards must be a list")
            for ref in marker["cards"]:
                _validate_card_ref(ref, path + ("cards",))
    _validate_card_ref(marker["entrant"], path + ("entrant",))


def _copy_entry_entrant_visible(observation: dict[str, Any], entrant: dict[str, Any]) -> bool:
    """The entrant at its pre-entry zone, as the chooser sees it: a public
    graveyard card, a card in its own hand, or a library card it knows or the
    decision-local library shows it (B38's Tinker entrant)."""
    projection = observation["projection"]
    seat = frozen_v4.SEATS.index(observation["acting_player"])
    zone = entrant["zone"]
    if zone == "Graveyard":
        return any(card["stable"] == entrant for cards in projection["graveyards"] for card in cards)
    if zone == "Hand":
        return any(card["stable"] == entrant for card in observation["own_hand"])
    if zone == "Library":
        search = observation["extensions"]["decision_local_library"]
        local = [] if search is None else [card["stable"] for card in search["cards"]]
        known = [entry["card"]["stable"] for entry in observation["known_library_cards"][seat]]
        return entrant in local or entrant in known
    return False


def _validate_copy_entry_menu(observation: dict[str, Any], actions: list[dict[str, Any]],
                              marker: dict[str, Any]) -> None:
    """B39: Rust remains the authority (B38); Python checks that the marker,
    the rows and the visible state agree. Copy step: one ChooseEffectTarget
    per candidate, in order, then finish. Option step: the numbered options
    of the entrant, the donor on the battlefield, and the meaning's evidence."""
    actor = observation["acting_player"]
    projection = observation["projection"]
    entrant = marker["entrant"]
    if marker["actor"] != actor:
        raise FeatureSchemaError("a copy-entry menu belongs to its chooser")
    if projection["engine_context"]["pending_effect"] is not None:
        raise FeatureSchemaError("a copy-entry checkpoint has no pending effect")
    if marker["producer_stack_index"] >= len(projection["stack"]):
        raise FeatureSchemaError("a copy-entry producer is a public stack entry")
    if entrant["owner"] != actor and entrant["zone"] != "Graveyard":
        raise FeatureSchemaError("a hidden-zone copy entrant is the chooser's own card")
    if not _copy_entry_entrant_visible(observation, entrant):
        raise FeatureSchemaError("a copy-entry entrant is a card the chooser sees in its pre-entry zone")
    battlefield = [card["stable"] for cards in projection["battlefield"] for card in cards]
    semantics = [action["semantic"] for action in actions]
    if marker["step"] == "copy":
        candidates = marker.get("candidates", [])
        keys = [frozen_v4._stable_key(ref) for ref in candidates]
        if any(ref not in battlefield for ref in candidates) or len(keys) != len(set(keys)):
            raise FeatureSchemaError("copy-entry candidates are distinct battlefield permanents")
        expected = [{"action_kind": "choose_effect_target", "actor": actor, "source": entrant,
                     "target": {"target_kind": "object", "object": ref}, "selected_count": 0,
                     "min_targets": 0, "max_targets": 1} for ref in candidates]
        expected.append({"action_kind": "finish_effect_selection", "actor": actor, "source": entrant,
                         "selected_count": 0})
        if semantics != expected:
            raise FeatureSchemaError("copy-entry rows are one target per candidate, in order, then finish")
        return
    count = marker["option_count"]
    if marker["donor"] not in battlefield:
        raise FeatureSchemaError("a copy-entry donor is a battlefield permanent")
    expected = [{"action_kind": "choose_effect_option", "actor": actor, "source": entrant,
                 "option_index": index, "option_count": count} for index in range(count)]
    if semantics != expected:
        raise FeatureSchemaError("copy-entry option rows are the entrant's numbered options")
    donor_card = marker["donor"]["card_db_id"]
    if marker["meaning"] == "painter_color":
        if (donor_card != PAINTER_SERVANT_ID or count != 5 or marker.get("colors") != PAINTER_COLORS
                or "cards" in marker):
            raise FeatureSchemaError("a copied Painter's Servant offers the five colors in order")
    else:
        cards = marker.get("cards", [])
        own_hand = [card["stable"] for card in observation["own_hand"]]
        if (donor_card != MOX_DIAMOND_ID or "colors" in marker or count != 1 + len(cards)
                or any(card not in own_hand for card in cards)
                or len({frozen_v4._stable_key(card) for card in cards}) != len(cards)):
            raise FeatureSchemaError("a copied Mox Diamond offers decline, then the chooser's hand lands")


def _copy_option_row(action: dict[str, Any], actor: str, registry: Any,
                     donor: dict[str, Any]) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """B39: the generic option row with one Card reference to the copied
    donor after its Source, and ``copy_of`` in its canonical form
    (``native_flat_tensorizer_v2.rs``, the FlatV9 copy-entry option arm)."""
    semantic = action["semantic"]
    canonical = {"action_kind": "choose_effect_option", "actor": "self",
                 "source": _canonical_card(semantic["source"], actor),
                 "option_index": semantic["option_index"], "option_count": semantic["option_count"],
                 "copy_of": _canonical_card(donor, actor)}
    rows, tokens, nodes = [], [], []
    for role, ref in (("source", semantic["source"]), ("card", donor)):
        row, token = frozen_v4._action_ref_row(role, 0, ref, actor, 0)
        rows.append(row)
        tokens.append(token)
        nodes.append(registry.resolve(ref))
    return _hashed_row(_action_columns(semantic, actor), canonical), rows, tokens, nodes


# -- W: life-payment Ward (B8, B9) ------------------------------------------------


def _ward_life_edges(base: dict[str, Any], payments: dict[str, Any] | None,
                     rule_h: "_RuleH") -> list[tuple[list[float], int, int]]:
    """Subroles 38 and 39 with V5's validation, layout and order."""
    if payments is None:
        return []
    actor = base["acting_player"]
    projection = base["projection"]
    stack = projection["stack"]
    engine = projection["engine_context"]
    ext = base["extensions"]
    edges = []

    def push(payment: dict[str, Any], source: dict[str, Any], subrole: int, trigger_index: int,
             source_node: int) -> None:
        index = payment["targeting_stack_index"]
        if index >= len(stack):
            raise FeatureSchemaError("a life Ward payment names a stack entry out of bounds")
        targeter = stack[index]
        if (targeter["controller"] != payment["payer"]
                or not any(target["target_kind"] == "object"
                           and frozen_v4._stable_key(target["object"]) == frozen_v4._stable_key(source)
                           for target in targeter["targets"])):
            raise FeatureSchemaError("a life Ward payment must bind its exact public targeter")
        target_node = rule_h.stack_source_node(index)
        extra = frozen_v4._seat_features(payment["payer"], actor) + [frozen_v4._number(payment["life"], 32.0)]
        edges.append((frozen_v4._edge_row("pending_context", index, subrole, trigger_index, extra),
                      source_node, target_node))

    pending = payments["pending"]
    if pending is not None:
        effect = engine["pending_effect"]
        choice = None if effect is None else effect["choice"]
        if (effect is None or effect["source"] is None or ext.get("pending_ward_payment") is not None
                or pending["payer"] != actor
                or projection["life_totals"][frozen_v4.SEATS.index(actor)] < pending["life"]
                or choice is None or choice["choice_kind"] != "boolean" or choice["purpose"] != "pay_cost"
                or choice["player"] != actor):
            raise FeatureSchemaError("a pending life Ward requires the acting payer's own payable boolean choice")
        push(pending, effect["source"], SUBROLE_WARD_LIFE_PENDING, 0,
             rule_h.context_node({"kind": "pending_effect"}))
    generic = {queued["stack_index"] for queued in ext.get("queued_ward_payments", [])}
    previous = -1
    for queued in payments["queued"]:
        index = queued["stack_index"]
        if (index <= previous or index >= len(stack) or stack[index]["stack_item_kind"] != "triggered_ability"
                or queued["payment"]["targeting_stack_index"] >= index or index in generic):
            raise FeatureSchemaError("queued life Wards are triggered abilities above their targeters, ascending")
        previous = index
        push(queued["payment"], stack[index]["source"], SUBROLE_WARD_LIFE_QUEUED, index,
             rule_h.context_node({"kind": "stack", "stack_index": index}))
    return edges


# -- L: member edges (B12) --------------------------------------------------------


def _legend_edges(base: dict[str, Any], admission: _AdmissionV12,
                  registry: Any) -> list[tuple[list[float], int, int]]:
    if admission.legend is None:
        return []
    actor = base["acting_player"]
    edges = []
    for index, group in enumerate(admission.legend):
        mine = group["controller"] == actor
        for member, rank in zip(group["members"], group["ranks"]):
            node = registry.resolve(member)
            extra = [float(mine), float(not mine), float(group["kept"] == member),
                     float(index < admission.legend_current), float(index == admission.legend_current)]
            edges.append((frozen_v4._edge_row("pending_context", index, SUBROLE_LEGEND_MEMBER, rank, extra),
                          node, node))
    return edges


# -- (f): PendingTrigger{p} records (B6, B22) --------------------------------------


def _pending_trigger_records_v12(observation: dict[str, Any]) -> dict[int, dict[str, Any]]:
    """features_v13.py's validation of the producer's frozen records:
    after every other context, at strictly increasing positions, each naming
    an actor-controlled pending trigger with a hidden source and its kind; and
    every reference to the same incarnation keeps its immutable facts."""
    records = observation["extensions"]["historical_public_sources"]
    frozen_v4.ListSpec(frozen_v4.HISTORICAL_PUBLIC_SOURCE_V7).validate(
        records, ("observation", "extensions", "historical_public_sources"),
    )
    pending = observation["projection"]["engine_context"]["pending_triggers"]
    actor = observation["acting_player"]
    hidden: dict[int, dict[str, Any]] = {}
    previous = -1
    for record in records:
        context = record["context"]
        if context["kind"] != "pending_trigger":
            if hidden:
                raise FeatureSchemaError("pending trigger source records must follow other history contexts")
            continue
        position = context["position"]
        if (position <= previous or position >= len(pending)
                or pending[position]["controller"] != actor or pending[position]["source"] is not None
                or pending[position]["trigger_kind"] != record["stack_item_kind"]):
            raise FeatureSchemaError("invalid historical pending trigger source position")
        hidden[position] = record["source"]
        previous = position
    if hidden:
        identities = {frozen_v4._stable_key(ref): frozen_v4._historical_stack_target_identity(ref)
                      for ref in hidden.values()}
        for ref in frozen_v4._iter_card_refs(observation):
            expected = identities.get(frozen_v4._stable_key(ref))
            if expected is not None and expected != frozen_v4._historical_stack_target_identity(ref):
                raise FeatureSchemaError("frozen trigger source changes immutable facts of the same incarnation")
    return hidden


def _without_pending_trigger_records(base: dict[str, Any]) -> dict[str, Any]:
    extensions = base["extensions"]
    records = extensions["historical_public_sources"]
    kept = [record for record in records if record["context"]["kind"] != "pending_trigger"]
    if len(kept) == len(records):
        return base
    return {**base, "extensions": {**extensions, "historical_public_sources": kept}}


# -- Action rows (B11, B30) ------------------------------------------------------


_DAMAGE_RANGE_SEMANTIC = frozen_v4.ObjectSpec({
    "action_kind": frozen_v4.E([DAMAGE_RANGE_ACTION_KIND]),
    "actor": frozen_v4.Seat(),
    "source": frozen_v4.CARD_STABLE_REF,
    "recipient": frozen_v4.TARGET_REF,
    "minimum": frozen_v4.I(frozen_v4.MODEL_INPUT, maximum=frozen_v4.I32_MAX),
    "maximum": frozen_v4.I(frozen_v4.MODEL_INPUT, maximum=frozen_v4.I32_MAX),
    "split_at": frozen_v4.I(frozen_v4.MODEL_INPUT, maximum=frozen_v4.I32_MAX),
    "upper_half": frozen_v4.B(frozen_v4.MODEL_INPUT),
})


def _action_columns(semantic: dict[str, Any], actor: str) -> list[float]:
    """The explicit columns of features_v7.py's ``_action_features`` for a
    semantic, without its classification; the caller appends the hash."""
    features = frozen_v4._one_hot(semantic["action_kind"], frozen_v4.ACTION_KINDS)
    features += frozen_v4._seat_features(semantic.get("actor"), actor)
    source_like = (semantic.get("source") or semantic.get("candidate") or semantic.get("card")
                   or semantic.get("attacker"))
    features += frozen_v4._card_ref_features(source_like, actor)
    target = semantic.get("target")
    if target:
        features += frozen_v4._one_hot(target["target_kind"], frozen_v4.TARGET_KINDS)
        features += (frozen_v4._seat_features(target.get("player"), actor) if target["target_kind"] == "player"
                     else frozen_v4._seat_features(None, actor))
    else:
        features += [0.0] * len(frozen_v4.TARGET_KINDS) + frozen_v4._seat_features(None, actor)
    features += [
        frozen_v4._number(semantic.get("ability_index", 0), 8.0),
        frozen_v4._number(semantic.get("remaining", 0), 8.0),
        frozen_v4._number(semantic.get("mode_index", 0), 8.0),
        frozen_v4._number(semantic.get("mode_count", 0), 8.0),
        frozen_v4._number(semantic.get("option_index", 0), 16.0),
        frozen_v4._number(semantic.get("option_count", 0), 16.0),
        frozen_v4._flag(semantic.get("pay", False)),
        frozen_v4._flag(semantic.get("change_target", False)),
        frozen_v4._flag(semantic.get("use_cost", False)),
        frozen_v4._flag(semantic.get("cast_it", False)),
        frozen_v4._number(len(semantic.get("cards", [])), 8.0),
        frozen_v4._number(len(semantic.get("attackers", [])), 16.0),
        frozen_v4._number(len(semantic.get("blockers", [])), 16.0),
        frozen_v4._number(len(semantic.get("pending_sources", [])), 16.0),
        frozen_v4._number(len(semantic.get("order", [])), 16.0),
        frozen_v4._number(semantic.get("selected_count", 0), 16.0),
        frozen_v4._number(semantic.get("min_targets", 0), 16.0),
        frozen_v4._number(semantic.get("max_targets", 0), 16.0),
        frozen_v4._number(semantic.get("number", 0), 16.0),
        frozen_v4._number(semantic.get("minimum", 0), 16.0),
        frozen_v4._number(semantic.get("maximum", 0), 16.0),
        frozen_v4._flag(semantic.get("value", False)),
    ]
    mana_choice = semantic.get("mana_choice")
    features += [1.0 if mana_choice is not None else 0.0]
    features += (frozen_v4._one_hot(mana_choice, frozen_v4.MANA_COLORS) if mana_choice is not None
                 else [0.0] * len(frozen_v4.MANA_COLORS))
    color = semantic.get("color")
    features += (frozen_v4._one_hot(color, frozen_v4.MANA_COLORS) if color is not None
                 else [0.0] * len(frozen_v4.MANA_COLORS))
    features += frozen_v4._one_hot(semantic.get("mode", frozen_v4.CAST_MODES[0]), frozen_v4.CAST_MODES)
    cost_kind = semantic.get("cost_kind", frozen_v4.COST_ONE_HOT_KINDS_V7[0])
    # Successor-only cost kinds keep an all-zero vector and their full name
    # in the hash (native_flat_tensorizer_v2.rs, the frozen cost slots).
    features += ([0.0] * len(frozen_v4.COST_ONE_HOT_KINDS_V7)
                 if cost_kind in ("ChooseCreatureOrRevealCreature", EXILE_FROM_HAND_COST_KIND,
                                  EXILE_CRAFT_MATERIAL_COST_KIND)
                 else frozen_v4._one_hot(cost_kind, frozen_v4.COST_ONE_HOT_KINDS_V7))
    choice = semantic.get("choice", frozen_v4.OPTIONAL_COST_CHOICES[0])
    features += ([0.0] * len(frozen_v4.OPTIONAL_COST_CHOICES) if choice == RETURN_PERMANENT_CHOICE
                 else frozen_v4._one_hot(choice, frozen_v4.OPTIONAL_COST_CHOICES))
    return features


def _hashed_row(columns: list[float], canonical_semantic: dict[str, Any]) -> list[float]:
    return columns + frozen_v4._digest_features("legal-action", {"semantic": canonical_semantic},
                                                frozen_v4.ACTION_HASH_DIM)


def _legend_row(action: dict[str, Any], actor: str, registry: Any, admission: _AdmissionV12,
                index: int) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """B11: ChooseTarget with one TargetObject(keep) reference; option_index is
    the keep's public rank, option_count the group size, number the group."""
    keep = action["semantic"]["keep"]
    group = admission.legend[admission.legend_current]
    size = len(group["members"])
    rank = group["ranks"][index]
    pseudo = {"action_kind": "choose_target", "actor": action["semantic"]["actor"],
              "target": {"target_kind": "object"}, "remaining": 1, "option_index": rank,
              "option_count": size, "number": admission.legend_current}
    canonical = {"action_kind": LEGEND_ACTION_KIND, "actor": "self", "keep": _canonical_card(keep, actor),
                 "keep_ordinal": rank, "group_index": admission.legend_current, "group_size": size}
    row, token = frozen_v4._action_ref_row("target_object", 0, keep, actor, 0)
    return _hashed_row(_action_columns(pseudo, actor), canonical), [row], [token], [registry.resolve(keep)]


def _attack_target_row(action: dict[str, Any], actor: str,
                       registry: Any) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """Rust's Cube attack-target row: ChooseTarget with the attacker's
    reference first, then an object target's."""
    semantic = action["semantic"]
    attacker = semantic["attacker"]
    target = semantic["target"]
    pseudo = {"action_kind": "choose_target", "actor": semantic["actor"], "attacker": attacker,
              "target": target, "remaining": 1}
    canonical_target = ({"player": _relative(target["player"], actor), "target_kind": "player"}
                        if target["target_kind"] == "player"
                        else {"object": _canonical_card(target["object"], actor), "target_kind": "object"})
    canonical = {"action_kind": ATTACK_TARGET_ACTION_KIND, "actor": "self",
                 "attacker": _canonical_card(attacker, actor), "target": canonical_target}
    rows, tokens, nodes = [], [], []
    row, token = frozen_v4._action_ref_row("attacker", 0, attacker, actor, 0)
    rows.append(row)
    tokens.append(token)
    nodes.append(registry.resolve(attacker))
    if target["target_kind"] == "object":
        row, token = frozen_v4._action_ref_row("target_object", 0, target["object"], actor, 0)
        rows.append(row)
        tokens.append(token)
        nodes.append(registry.resolve(target["object"]))
    return _hashed_row(_action_columns(pseudo, actor), canonical), rows, tokens, nodes


def _damage_range_row(action: dict[str, Any], actor: str,
                      registry: Any) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """B30: ChooseEffectBoolean with the recipient's target columns, the
    split and bounds, and Source followed by an object recipient's reference."""
    semantic = action["semantic"]
    recipient = semantic["recipient"]
    pseudo = {"action_kind": "choose_effect_boolean", "actor": semantic["actor"], "source": semantic["source"],
              "target": recipient, "number": semantic["split_at"], "minimum": semantic["minimum"],
              "maximum": semantic["maximum"], "value": semantic["upper_half"]}
    canonical = frozen_v4._canonical_model_value(
        semantic, _DAMAGE_RANGE_SEMANTIC, ("legal_action", "semantic"), frozen_v4._CanonicalContext(actor),
    )
    references = [("source", semantic["source"])]
    if recipient["target_kind"] == "object":
        references.append(("target_object", recipient["object"]))
    rows, tokens, nodes = [], [], []
    for role, ref in references:
        row, token = frozen_v4._action_ref_row(role, 0, ref, actor, 0)
        rows.append(row)
        tokens.append(token)
        nodes.append(registry.resolve(ref))
    return _hashed_row(_action_columns(pseudo, actor), canonical), rows, tokens, nodes


def _land_type_mana_row(action: dict[str, Any], actor: str,
                        registry: Any) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """CubeV1 uses the ordinary mana columns with number 1, but hashes the
    land-type semantic without that internal marker."""
    semantic = action["semantic"]
    source = semantic["source"]
    pseudo = {**semantic, "action_kind": "activate_mana_ability", "number": 1}
    canonical = {**semantic, "actor": "self", "source": _canonical_card(source, actor)}
    row, token = frozen_v4._action_ref_row("source", 0, source, actor, 0)
    return _hashed_row(_action_columns(pseudo, actor), canonical), [row], [token], [registry.resolve(source)]


def _named_cost_row(action: dict[str, Any], actor: str,
                    registry: Any) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """Rust's Cube pitch-cost row (B30) and its craft material row (issue
    1606): the frozen cost slots all zero and the full cost name in the
    hash."""
    semantic = action["semantic"]
    canonical = {"action_kind": "choose_cost_target", "actor": "self",
                 "source": _canonical_card(semantic["source"], actor),
                 "candidate": _canonical_card(semantic["candidate"], actor),
                 "remaining": semantic["remaining"], "cost_kind": semantic["cost_kind"]}
    rows, tokens, nodes = [], [], []
    for role in ("source", "candidate"):
        row, token = frozen_v4._action_ref_row(role, 0, semantic[role], actor, 0)
        rows.append(row)
        tokens.append(token)
        nodes.append(registry.resolve(semantic[role]))
    return _hashed_row(_action_columns(semantic, actor), canonical), rows, tokens, nodes


def _return_permanent_row(action: dict[str, Any],
                          actor: str) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """(l), issue 1606: the frozen choice slots all zero and the choice's name
    in the hash."""
    semantic = action["semantic"]
    canonical = {"action_kind": "choose_optional_cost_which", "actor": "self", "choice": RETURN_PERMANENT_CHOICE}
    return _hashed_row(_action_columns(semantic, actor), canonical), [], [], []


def _creature_answer(option: Any) -> int:
    """The engine's answer behind one option of a creature choice
    (``standard_creature_choices_v1.rs``, ``options`` and
    ``public_option``)."""
    if option in ("Decline", "PayWhiteBlackAndTwoLife"):
        return int(option != "Decline")
    if isinstance(option, dict) and len(option) == 1:
        (kind, value), = option.items()
        if kind == "PayGreen" and type(value) is int and 1 <= value <= frozen_v4.U8:
            return value
        if kind == "RemoveCounter" and value in COUNTER_KINDS:
            return COUNTER_KINDS.index(value) + 1
    raise FeatureSchemaError("unknown creature choice option")


def _exiled_copies(raw: dict[str, Any], options: list[Any]) -> list[dict[str, Any]]:
    """The card each option of Assimilation Aegis's choice copies. The options
    name the cards the Aegis exiled in exile order (``standard_cards_v1.rs``,
    ``aegis_choice_candidates``), so they must be exactly those among its
    exiled cards that carry one of the names."""
    projection = raw["projection"]
    source = frozen_v4._stable_key(projection["engine_context"]["pending_effect"]["source"])
    exiled = {frozen_v4._stable_key(relation["object"]) for relation in projection["object_relations"]
              if relation["relation_kind"] == "exiled_by" and frozen_v4._stable_key(relation["exiled_by"]) == source}
    wanted = [option["CopyExiledCreature"]["card_def"] for option in options]
    cards = [card["stable"] for card in projection["exile"]
             if frozen_v4._stable_key(card["stable"]) in exiled and card["stable"]["card_db_id"] in wanted]
    if [card["card_db_id"] for card in cards] != wanted:
        raise FeatureSchemaError("each option to copy an exiled creature names one card its source exiled")
    return cards


def _row_facts(raw: dict[str, Any], actions: list[dict[str, Any]],
               admission: _AdmissionV12) -> list[tuple[str, Any] | None]:
    """Issue 1606: what a row says beyond its frozen action, as its canonical
    name and the value. ``loyalty_x``: the X already chosen for the loyalty
    ability whose targets the menu asks for; a row that would not carry it
    refuses (``former_refusals_v1.rs``, ``loyalty_x_row_v1``). ``answer`` or
    ``copy_of``: what a creature choice's option does. A number 0 reads like
    the ordinary row (``native_flat_tensorizer_v2.rs``,
    ``admit_choice_number_v9``)."""
    engine = raw["projection"]["engine_context"]
    pending, effect = engine["pending_activation"], engine["pending_effect"]
    x = None if pending is None else pending.get("loyalty_x")
    if x is not None:
        if type(x) is not int or not 0 <= x <= frozen_v4.U8:
            raise FeatureSchemaError("pending_activation.loyalty_x must be a u8")
        if any(action["semantic"]["action_kind"] not in _LOYALTY_X_KINDS or _is_stack_target_row(action)
               for action in actions):
            raise FeatureSchemaError("pending_activation.loyalty_x stands on the rows of its own target menu")
        return [("loyalty_x", x) if x else None] * len(actions)
    choice = None if effect is None else effect["choice"]
    options = None if choice is None else choice.get("creature_options")
    if options is None or admission.marker is not None:
        # An interposed menu belongs to its own source, not to the suspended
        # effect.
        return [None] * len(actions)
    if not isinstance(options, list) or len(options) != len(actions):
        raise FeatureSchemaError("creature_options must say what each option of the menu does")
    if all(isinstance(option, dict) and set(option) == {"CopyExiledCreature"} for option in options):
        return [("copy_of", card) for card in _exiled_copies(raw, options)]
    answers = [_creature_answer(option) for option in options]
    return [("answer", answer) if answer else None for answer in answers]


def _unclassified_v7_row(action: dict[str, Any], actor: str, registry: Any, fact: tuple[str, Any] | None = None,
                         ) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """features_v7.py's row for an action its classification refuses only for
    a range V12 admits (a single-option choice, B30), or for one with a
    ``fact`` of ``_row_facts``: a number stands in the ``number`` column, a
    card follows the row's own references."""
    semantic = action["semantic"]
    canonical = frozen_v4._canonical_model_value(action, frozen_v4.LEGAL_ACTION_SPEC, ("legal_action",),
                                                 frozen_v4._CanonicalContext(actor))
    references = frozen_v4._action_card_refs(semantic, registry)
    if fact is not None:
        name, value = fact
        if isinstance(value, dict):
            references.append(("card", 0, value, 0, registry.resolve(value)))
            canonical["semantic"][name] = _canonical_card(value, actor)
        else:
            semantic = {**semantic, "number": value}
            canonical["semantic"][name] = value
    features = _action_columns(semantic, actor) + frozen_v4._digest_features(
        "legal-action", canonical, frozen_v4.ACTION_HASH_DIM)
    rows, tokens, nodes = [], [], []
    for role, order_index, ref, associated_order, node in references:
        row, token = frozen_v4._action_ref_row(role, order_index, ref, actor, associated_order)
        rows.append(row)
        tokens.append(token)
        nodes.append(node)
    return features, rows, tokens, nodes


def _row_kind(action: dict[str, Any]) -> str:
    """Which encoder writes an action's row: ``v7`` for every action the
    frozen reference classifies."""
    semantic = action.get("semantic") if isinstance(action, dict) else None
    if not isinstance(semantic, dict):
        raise FeatureSchemaError("legal action requires a semantic object")
    kind = semantic.get("action_kind")
    if kind == LEGEND_ACTION_KIND:
        return "legend"
    if _is_stack_target_row(action):
        return "stack_target"
    if kind == ATTACK_TARGET_ACTION_KIND:
        return "attack_target"
    if kind == DAMAGE_RANGE_ACTION_KIND:
        return "damage_range"
    if kind == LAND_TYPE_MANA_ACTION_KIND:
        return "land_type_mana"
    if kind == "choose_cost_target" and semantic.get("cost_kind") == EXILE_FROM_HAND_COST_KIND:
        return "exile_from_hand"
    if kind == "choose_cost_target" and semantic.get("cost_kind") == EXILE_CRAFT_MATERIAL_COST_KIND:
        return "craft_material"
    if kind == "choose_optional_cost_which" and semantic.get("choice") == RETURN_PERMANENT_CHOICE:
        return "return_permanent"
    if kind == "choose_effect_option" and semantic.get("option_count") == 1:
        return "single_option"
    return "v7"


def _classify_action_v12(action: dict[str, Any], row_kind: str, actor: str) -> None:
    """features_v7.py's ``assert_action_classified`` for its own rows, and
    each V12 row's own shape."""
    if row_kind == "v7":
        frozen_v4.assert_action_classified(action)
        return
    if (not isinstance(action, dict) or set(action) != {"schema_version", "selected_index", "stable_id",
                                                         "display_text", "semantic"}
            or type(action["schema_version"]) is not int or type(action["selected_index"]) is not int
            or not isinstance(action["stable_id"], str)
            or not (action["display_text"] is None or isinstance(action["display_text"], str))):
        raise FeatureSchemaError("legal action fields mismatch")
    semantic = action["semantic"]
    path = ("legal_action", "semantic")
    if row_kind == "legend":
        if set(semantic) != {"action_kind", "actor", "candidates", "keep"} or semantic["actor"] not in frozen_v4.SEATS:
            raise FeatureSchemaError("choose_legend_permanent requires actor, candidates and keep")
        _validate_card_ref(semantic["keep"], path + ("keep",))
        if not isinstance(semantic["candidates"], list):
            raise FeatureSchemaError("choose_legend_permanent candidates must be a list")
        for ref in semantic["candidates"]:
            _validate_card_ref(ref, path + ("candidates",))
    elif row_kind == "attack_target":
        target = semantic.get("target")
        if (set(semantic) != {"action_kind", "actor", "attacker", "target"} or semantic["actor"] not in frozen_v4.SEATS
                or not isinstance(target, dict)
                or not ((set(target) == {"target_kind", "player"} and target["target_kind"] == "player"
                         and target["player"] in frozen_v4.SEATS)
                        or (set(target) == {"target_kind", "object"} and target["target_kind"] == "object"))):
            raise FeatureSchemaError("choose_attack_target requires actor, attacker and a player or object target")
        _validate_card_ref(semantic["attacker"], path + ("attacker",))
        if target["target_kind"] == "object":
            _validate_card_ref(target["object"], path + ("target", "object"))
        if semantic["attacker"]["controller"] != semantic["actor"] or semantic["attacker"]["zone"] != "Battlefield":
            raise FeatureSchemaError("an attack target belongs to the actor's own attacker")
    elif row_kind == "damage_range":
        _DAMAGE_RANGE_SEMANTIC.validate(semantic, path)
        minimum, maximum = semantic["minimum"], semantic["maximum"]
        if minimum >= maximum or semantic["split_at"] != minimum + (maximum - minimum) // 2:
            raise FeatureSchemaError("combat damage choice must bisect a range of at least two amounts")
    elif row_kind == "land_type_mana":
        if (set(semantic) != {"action_kind", "actor", "source", "mana_choice"}
                or semantic["actor"] not in frozen_v4.SEATS or semantic["mana_choice"] not in MANA_COLORS[:5]):
            raise FeatureSchemaError("activate_land_type_mana_v1 requires actor, source and a WUBRG mana_choice")
        _validate_card_ref(semantic["source"], path + ("source",))
        if semantic["source"]["controller"] != actor or semantic["source"]["zone"] != "Battlefield":
            raise FeatureSchemaError("a land-type mana source must be on the actor's battlefield")
    elif row_kind in ("exile_from_hand", "craft_material"):
        if (set(semantic) != {"action_kind", "actor", "source", "candidate", "cost_kind", "remaining"}
                or semantic["actor"] not in frozen_v4.SEATS
                or type(semantic["remaining"]) is not int or not 1 <= semantic["remaining"] <= 255):
            raise FeatureSchemaError(f"an {semantic['cost_kind']} cost requires actor, source, candidate and remaining")
        _validate_card_ref(semantic["source"], path + ("source",))
        candidate = semantic["candidate"]
        _validate_card_ref(candidate, path + ("candidate",))
        if row_kind == "exile_from_hand":
            if candidate["zone"] != "Hand" or candidate["owner"] != semantic["actor"]:
                raise FeatureSchemaError("an exile-from-hand cost candidate is a card in the actor's own hand")
        elif not (candidate["zone"] == "Battlefield" and candidate["controller"] == semantic["actor"]
                  or candidate["zone"] == "Graveyard" and candidate["owner"] == semantic["actor"]):
            raise FeatureSchemaError("a craft material is the actor's permanent or a card in their own graveyard")
    elif row_kind == "return_permanent":
        if set(semantic) != {"action_kind", "actor", "choice"} or semantic["actor"] not in frozen_v4.SEATS:
            raise FeatureSchemaError("a cost to return a permanent requires actor and choice")
    elif row_kind == "stack_target":
        if (set(semantic) != {"action_kind", "actor", "source", "remaining", "target"}
                or semantic["actor"] not in frozen_v4.SEATS
                or type(semantic["remaining"]) is not int or not 1 <= semantic["remaining"] <= 255):
            raise FeatureSchemaError("a stack-item target row requires actor, source, remaining and target")
        _validate_card_ref(semantic["source"], path + ("source",))
    elif row_kind == "single_option":
        frozen_v4.LEGAL_ACTION_SPEC.validate(action, ("legal_action",))
        if semantic["option_index"] != 0:
            raise FeatureSchemaError("a single-option choice offers its one option")
    else:
        raise FeatureSchemaError(f"unknown V12 row kind {row_kind!r}")


def _validate_legal_actions_v12(actions: Any, actor: str) -> list[str]:
    """features_v7.py's ``validate_legal_actions_contract`` with V12's rows."""
    if not isinstance(actions, list):
        raise FeatureSchemaError("legal_actions must be a list")
    if not actions:
        raise FeatureSchemaError("decision has no legal actions")
    kinds = []
    seen_stable: set[str] = set()
    for i, action in enumerate(actions):
        row_kind = _row_kind(action)
        _classify_action_v12(action, row_kind, actor)
        if action["schema_version"] != 5:
            raise FeatureSchemaError("legal action schema mismatch")
        if action["selected_index"] != i:
            raise FeatureSchemaError("legal action selected_index is not contiguous")
        if not action["stable_id"].startswith("legal-action-v5:"):
            raise FeatureSchemaError("legal action stable_id must use the legal-action-v5 prefix")
        if action["stable_id"] in seen_stable:
            raise FeatureSchemaError("duplicate legal action stable_id")
        seen_stable.add(action["stable_id"])
        if action["semantic"]["actor"] != actor:
            raise FeatureSchemaError("legal action actor does not match acting_player")
        kinds.append(row_kind)
    if "legend" in kinds and set(kinds) != {"legend"}:
        raise FeatureSchemaError("a legend menu holds only legend rows")
    if "damage_range" in kinds:
        if kinds != ["damage_range", "damage_range"]:
            raise FeatureSchemaError("a combat damage menu offers two halves of one range")
        lower, upper = (action["semantic"] for action in actions)
        if lower["upper_half"] or upper != {**lower, "upper_half": True}:
            raise FeatureSchemaError("combat damage choices must offer the lower half, then the upper half")
    return kinds


def _validate_decision_contract_v12(observation: dict[str, Any], actions: list[dict[str, Any]],
                                    admission: _AdmissionV12, raw: dict[str, Any],
                                    public_actions: list[dict[str, Any]]) -> list[str]:
    """B27: features_v7.py's ``validate_decision_contract``; for a marked
    decision, the B25 binding replaces the pending-effect menu check."""
    actor = observation["acting_player"]
    kinds = _validate_legal_actions_v12(actions, actor)
    if (admission.legend is not None) != ("legend" in kinds):
        raise FeatureSchemaError("legend rows appear exactly at the pending legend checkpoint")
    if admission.legend is not None:
        _validate_legend_menu(observation, actions, admission)
    if "stack_target" in kinds:
        # B16: a cast-time StackItem menu stays refused.
        if not admission.trigger_targets:
            raise FeatureSchemaError("stack-item target rows belong to the first pending trigger's target menu")
        stack = observation["projection"]["stack"]
        for action, row_kind in zip(actions, kinds):
            if row_kind == "stack_target":
                target = action["semantic"]["target"]
                _validate_stack_item_target(target, stack, ("legal_action", "semantic", "target"), None)
                if "stack_index" not in target:
                    raise FeatureSchemaError("a stack-item target row names a live entry")
    if "return_permanent" in kinds and not admission.return_permanent:
        raise FeatureSchemaError("a cost to return a permanent is offered beside the decline alone")
    frozen_v4._validate_spell_copy_legal_actions(observation, actions)
    if admission.copy_entry is not None:
        # (j) B39: the copy-entry binding replaces the pending-effect menu
        # check (B27); an option step's rows carry the donor.
        if admission.marker is not None:
            raise FeatureSchemaError("a copy-entry decision carries no interposed marker")
        # Rust exports the marker, its candidates and their legal actions as
        # public references. Check the evidence before applying private ids.
        _validate_copy_entry_menu(raw, public_actions, admission.copy_entry)
        if admission.copy_entry["step"] == "option":
            kinds = ["copy_option"] * len(kinds)
    elif admission.marker is not None:
        _validate_interposed_menu(raw, public_actions, admission.marker)
    else:
        frozen_v4._validate_pending_effect_legal_actions(observation, actions)
    _validate_policy_surface_v12(observation, actions)
    cost = observation["extensions"]["pending_cast_object_cost"]
    chosen_cost = observation["extensions"]["pending_chosen_creature_cost"]
    for index, action in enumerate(actions):
        semantic = action["semantic"]
        if semantic["action_kind"] == LAND_TYPE_MANA_ACTION_KIND:
            # A past incarnation can still resolve through a paid-cost node.
            source = public_actions[index]["semantic"]["source"]
            if not any(card["stable"] == source for card in raw["projection"]["battlefield"][_seat_index(actor)]):
                raise FeatureSchemaError("a land-type mana source must match a live battlefield card")
        if semantic["action_kind"] == "choose_cost_target" and semantic["cost_kind"] == "ChooseCreatureOrRevealCreature":
            if (chosen_cost is None or semantic["source"] != chosen_cost["source"]
                    or semantic["remaining"] != 1
                    or semantic["candidate"]["zone"] != chosen_cost["selected_zone"]
                    or semantic["candidate"]["controller"] != observation["acting_player"]):
                raise FeatureSchemaError("chosen-creature action requires its selected cost branch and own candidate")
        if semantic["action_kind"] != "choose_cost_target" or semantic["cost_kind"] != "ExileFromGraveyard":
            continue
        if cost is None:
            raise FeatureSchemaError("graveyard exile cost action requires its V7 pending object cost")
        if semantic["source"] != cost["source"] or semantic["remaining"] != cost["remaining_count"]:
            raise FeatureSchemaError("Escape action must match the declared source and remaining cost")
        candidate = semantic["candidate"]
        own_graveyard = [card["stable"] for card in
                         observation["projection"]["graveyards"][frozen_v4.SEATS.index(observation["acting_player"])]]
        if (candidate not in own_graveyard or candidate in cost["selected"]
                or candidate["arena_id"] == cost["source"]["arena_id"]):
            raise FeatureSchemaError("Escape action candidate must be an unselected own graveyard card")
    return kinds


def _validate_policy_surface_v12(observation: dict[str, Any], actions: list[dict[str, Any]]) -> None:
    """features_v7.py's ``_validate_policy_surface_legal_actions``, with the
    Cube blocker filter (B32): Rust keeps only the inclusion rows from which
    a nonempty block can still reach the attacker's minimum blockers with the
    unanswered suffix (``flat_action_v3.rs``, the forced menace filter)."""
    context = observation["projection"]["policy_surface_context"]
    private = context["private_combat_selection"]
    if context["current_stage"] != "blocker_inclusion" or private is None or private["attacker"] is None:
        frozen_v4._validate_policy_surface_legal_actions(observation, actions)
        return
    attacker = private["attacker"]
    cards = [card for seat in observation["projection"]["battlefield"] for card in seat
             if card["stable"] == attacker]
    if len(cards) != 1:
        raise FeatureSchemaError("blocker inclusion attacker must be a visible battlefield card")
    minimum = cards[0]["characteristics"]["effective_keywords"]["minimum_blockers"]
    selected = len(private["selected"])
    remaining = len(private["remaining_after_current"])
    feasible = [include for include in (False, True)
                if selected + include == 0 or selected + include + remaining >= minimum]
    if [action["semantic"].get("include") for action in actions] != feasible:
        raise FeatureSchemaError("blocker inclusion rows must be exactly the feasible inclusions")
    if len(feasible) == 2:
        frozen_v4._validate_policy_surface_legal_actions(observation, actions)
        return
    # The frozen check expects both rows: validate the offered row in its
    # place beside its infeasible sibling.
    offered = actions[0]
    full = []
    for index, include in enumerate((False, True)):
        row = copy.deepcopy(offered)
        row["semantic"]["include"] = include
        row["selected_index"] = index
        full.append(row)
    frozen_v4._validate_policy_surface_legal_actions(observation, full)


# -- The admission of one decision -------------------------------------------------


def _leading_trigger_source(observation: dict[str, Any]) -> dict[str, Any] | None:
    """The first pending trigger's source: its projected source, or, when
    that source ceased to exist or is hidden, the producer's
    ``PendingTrigger{0}`` record (``policy_observation_v7.rs``), which Rust's
    frozen-source resolution binds (``flat_action_v4.rs``)."""
    triggers = observation["projection"]["engine_context"]["pending_triggers"]
    if not triggers:
        return None
    if triggers[0]["source"] is not None:
        return triggers[0]["source"]
    for record in observation["extensions"]["historical_public_sources"]:
        context = record["context"]
        if context["kind"] == "pending_trigger" and context["position"] == 0:
            return record["source"]
    return None


def _first_trigger_target_menu(observation: dict[str, Any], actions: list[dict[str, Any]]) -> bool:
    """Ruling B-F: whether the menu is the first pending trigger's own target
    selection (``engine.rs`` drains pending triggers one at a time and asks
    the first one's targets before it reaches the stack)."""
    engine = observation["projection"]["engine_context"]
    source = _leading_trigger_source(observation)
    if (engine["current_stage"] != "pending_triggers" or source is None
            or not isinstance(actions, list) or not actions):
        return False
    return all(isinstance(action, dict) and isinstance(action.get("semantic"), dict)
               and action["semantic"].get("action_kind") in _TRIGGER_TARGET_KINDS
               and action["semantic"].get("source") == source for action in actions)


def _return_permanent_menu(actions: Any) -> bool:
    """(l): the decline, then the return (``rl.rs``,
    ``legal_action_candidates_v1``)."""
    return (isinstance(actions, list)
            and all(isinstance(action, dict) and isinstance(action.get("semantic"), dict) for action in actions)
            and [(action["semantic"].get("action_kind"), action["semantic"].get("choice")) for action in actions]
            == [("choose_optional_cost_which", choice) for choice in ("Decline", RETURN_PERMANENT_CHOICE)])


def _admission(raw: dict[str, Any], extension: dict[str, Any], actions: list[dict[str, Any]], *,
               extends_face_down_grants: bool) -> _AdmissionV12:
    engine = raw["projection"]["engine_context"]
    legend = current = None
    if "pending_legend_rule" in engine:
        legend, current = _legend_groups(raw, engine["pending_legend_rule"])
    marker = extension.get("interposed_effect_choice")
    if marker is not None:
        _validate_marker_shape(marker)
    copy_entry = extension.get("copy_entry_choice")
    if copy_entry is not None:
        _validate_copy_entry_shape(copy_entry)
    stack_observation = bool(_stack_targets(raw))
    stack_targets = stack_observation or (
        isinstance(actions, list) and any(_is_stack_target_row(action) for action in actions))
    # W and S observation, R1 and IR can coexist with a library search.
    # IR requires a grant extension to another reference of the incarnation.
    search_tie = raw["extensions"].get("decision_local_library") is not None and (
        stack_observation
        or extension.get("ward_life_payments") is not None
        or bool(extension.get("departed_hideaway_links"))
        or extends_face_down_grants
    )
    return _AdmissionV12(marker=marker, copy_entry=copy_entry, legend=legend, legend_current=current or 0, stack_targets=stack_targets,
                         trigger_targets=legend is None and _first_trigger_target_menu(raw, actions),
                         search_tie=search_tie, return_permanent=_return_permanent_menu(actions))


# -- The in-game encoder ---------------------------------------------------------


class _FrozenSourceRegistry:
    """Ruling B-F with a ceased or hidden leading trigger source: the menu's
    references to that source bind its ``PendingTrigger{0}`` record's row, as
    Rust's frozen-source resolution does (``flat_action_v4.rs``
    ``pending_trigger_frozen_source_components_v4``). Every other reference
    resolves through the frozen registry."""

    def __init__(self, registry: Any, source: dict[str, Any], node: int) -> None:
        self._registry = registry
        self._source = source
        self._node = node

    def resolve(self, ref: dict[str, Any]) -> int:
        self._registry.validate_ref(ref)
        if ref == self._source:
            return self._node
        return self._registry.resolve(ref)

    def __getattr__(self, name: str) -> Any:
        return getattr(self._registry, name)


@dataclass(frozen=True)
class _NodesV12:
    """The final node of every ``PendingTrigger{p}`` record, the map from a
    frozen-registry node to its final node (identity outside rule H's
    canonical order), and the actor's face-down grants extended across each
    incarnation (B42-B43), which the staged rows apply as the unstaged menu
    does."""
    trigger: dict[int, int]
    remap: dict[int, int]
    grants: list[tuple[dict[str, Any], int]] = field(default_factory=list)

    def final(self, node: int) -> int:
        return self.remap.get(node, node)


def _historical_target_ordinals(observation: dict[str, Any], registry: Any, rows: list[list[float]],
                                groups: list[int]) -> None:
    """Rust's ordinal for a historical stack-target row (P, parity for rows
    Rust already encodes): 65536 times the stack index plus the target's
    slot among all of its entry's targets, at the first target naming it
    (``flat_policy_v2.rs`` ``register_objects``). features_v7.py numbers
    these rows by a running count of object targets instead, which agrees
    only below stack index 1 with no earlier player target."""
    target_group = frozen_v4._group_id("stack_target")
    assigned: set[int] = set()
    for stack_index, item in enumerate(observation["projection"]["stack"]):
        for slot, target in enumerate(item["targets"]):
            if target["target_kind"] != "object":
                continue
            node = registry.resolve_historical_stack_target_node(target["object"])
            if groups[node] != target_group or node in assigned:
                continue
            assigned.add(node)
            rows[node][-1] = frozen_v4._number(stack_index * 65536 + slot, 64.0)


def _encode_in_game(base: dict[str, Any], raw: dict[str, Any], extension: dict[str, Any],
                    actions: list[dict[str, Any]], admission: _AdmissionV12, public_actions: list[dict[str, Any]],
                    face_down: list[tuple[dict[str, Any], int]]) -> tuple[Any, Any]:
    """features_v10.py's in-game path (features_v7.py's encoder) with V12's
    validator, contract and rows. Returns the FlatV7 decision and its node
    registry."""
    v10 = predecessor.predecessor
    v10._refuse_numeric_choice(actions)
    frozen_v4.OBSERVATION_SPEC.validate(base, ("observation",))
    _validate_extensions_v12(base, admission)
    _validate_observation_semantics_v12(base, admission)
    if base["schema_version"] != 6:
        raise FeatureSchemaError("observation schema mismatch")
    kinds = _validate_decision_contract_v12(base, actions, admission, raw, public_actions)
    hidden = _pending_trigger_records_v12(base)
    actor = base["acting_player"]
    # The producer's records, pending triggers included, enter the state hash
    # (policy_observation_v7.rs); their rows follow every frozen row.
    state = frozen_v4._state_features(base)
    by_name = "hand_rule" in extension
    if by_name:
        base = _with_hands_by_name(base)
        actions = _with_effect_source_by_name(base, actions)
    stripped = _without_pending_trigger_records(base)
    pending_copy = stripped["projection"]["engine_context"]["pending_spell_copy"]
    objects = frozen_v4._objects
    if by_name:
        objects = _objects_by_name
    elif pending_copy is not None and pending_copy["inherited_target"]["target_kind"] == "object":
        objects = _objects_with_inherited_target
    registry, object_rows, object_tokens, object_groups, object_node_ids, edge_rows, edge_sources, edge_targets = (
        objects(stripped))
    tables = {"rows": object_rows, "tokens": object_tokens, "groups": object_groups, "node_ids": object_node_ids,
              "edge_rows": edge_rows, "edge_sources": edge_sources, "edge_targets": edge_targets}
    if admission.stack_targets or by_name:
        # Only on a decision A4 admits for S, and in a game that keeps hands by
        # name, which no earlier reference reads: every other decision keeps
        # the frozen chain's rows, byte for byte.
        _historical_target_ordinals(stripped, registry, object_rows, object_groups)
    trigger_nodes: dict[int, int] = {}
    if hidden:
        records = base["extensions"]["historical_public_sources"]
        ordinal_base = len(base["projection"]["stack"]) + 1
        ext = base["extensions"]
        edge_at = (len(edge_rows) - len(ext.get("queued_ward_payments", []))
                   - int(ext.get("pending_ward_payment") is not None))
        new_edges, new_nodes = [], []
        for offset, (position, source) in enumerate(hidden.items()):
            # One unlinked row per record, even for one incarnation, in
            # historical record order, as Rust appends them.
            row, token = frozen_v4._card_public_features(
                frozen_v4._blank_public_from_ref(source, "pending"), actor, ordinal_base + position, "pending",
            )
            node = len(object_rows)
            object_rows.append(row)
            object_tokens.append(token)
            object_groups.append(frozen_v4._group_id("pending_context"))
            object_node_ids.append(node)
            new_nodes.append(node)
            trigger_nodes[position] = node
            new_edges.append(frozen_v4._edge_row("pending_context", len(records) - len(hidden) + offset, 35))
        edge_rows[edge_at:edge_at] = new_edges
        edge_sources[edge_at:edge_at] = new_nodes
        edge_targets[edge_at:edge_at] = new_nodes
    # Rule H (B20, B22): on a decision A4 admits for S, each hidden
    # occurrence's slots move to its single detached node.
    rule_h = _RuleH(base, stripped, registry, tables, trigger_nodes, admission.stack_targets)
    records = base["extensions"]["historical_public_sources"]
    pending_record = next((index for index, record in enumerate(records)
                           if record["context"]["kind"] == "pending_effect"), None)
    if pending_record is not None:
        public_source = raw["extensions"]["historical_public_sources"][pending_record]["source"]
        if any(action["semantic"].get("source") == public_source for action in public_actions):
            _check_record_card(public_source, rule_h.record_nodes[pending_record], tables,
                               PENDING_EFFECT_SOURCE_CARD_ERROR)
    action_rows, ref_rows, ref_tokens, ref_actions, ref_nodes = [], [], [], [], []
    rows_registry = registry
    if admission.trigger_targets and base["projection"]["engine_context"]["pending_triggers"][0]["source"] is None:
        if 0 not in trigger_nodes:
            raise FeatureSchemaError("a frozen trigger source's target menu requires its PendingTrigger{0} record")
        rows_registry = _FrozenSourceRegistry(registry, hidden[0], trigger_nodes[0])
    facts = _row_facts(raw, actions, admission)
    for index, (action, row_kind) in enumerate(zip(actions, kinds)):
        if row_kind == "v7":
            row, refs, tokens, nodes = (
                frozen_v4._action_features(action, actor, rows_registry) if facts[index] is None
                else _unclassified_v7_row(action, actor, rows_registry, facts[index]))
            # Slot 7: a pending-effect row's Source reference names the
            # record's node.
            if (pending_record in rule_h.moved and action["semantic"]["action_kind"] in _EFFECT_ACTION_KINDS
                    and nodes and nodes[0] == rule_h.moved[pending_record][0]):
                nodes = [rule_h.moved[pending_record][1]] + nodes[1:]
        elif row_kind == "stack_target":
            row, refs, tokens, nodes = _stack_target_row(action, actor, rows_registry, base, rule_h, raw)
        elif row_kind == "legend":
            row, refs, tokens, nodes = _legend_row(action, actor, registry, admission, index)
        elif row_kind == "attack_target":
            row, refs, tokens, nodes = _attack_target_row(action, actor, registry)
        elif row_kind == "damage_range":
            row, refs, tokens, nodes = _damage_range_row(action, actor, registry)
        elif row_kind == "land_type_mana":
            row, refs, tokens, nodes = _land_type_mana_row(action, actor, registry)
        elif row_kind in ("exile_from_hand", "craft_material"):
            row, refs, tokens, nodes = _named_cost_row(action, actor, registry)
        elif row_kind == "return_permanent":
            row, refs, tokens, nodes = _return_permanent_row(action, actor)
        elif row_kind == "copy_option":
            row, refs, tokens, nodes = _copy_option_row(action, actor, registry,
                                                        admission.copy_entry["donor"])
        else:
            row, refs, tokens, nodes = _unclassified_v7_row(action, actor, registry)
        action_rows.append(row)
        ref_rows.extend(refs)
        ref_tokens.extend(tokens)
        ref_nodes.extend(nodes)
        ref_actions.extend([index] * len(refs))
    # The V9 additions follow every FlatV8 edge: stack-item targets (S),
    # life Ward (W), then legend members (L), as the Rust V9 tensorizer
    # appends them (flat_policy_v6/additions_v1.rs).
    stack_edges, v9_rows = _stack_target_edges(raw, registry, rule_h, face_down)
    additions = (stack_edges + _ward_life_edges(base, extension.get("ward_life_payments"), rule_h)
                 + _legend_edges(base, admission, registry))
    for row, source, target in additions:
        edge_rows.append(row)
        edge_sources.append(source)
        edge_targets.append(target)
    remap: dict[int, int] = {}
    if admission.stack_targets:
        order = rule_h.permutation(len(object_rows), v9_rows)
        if order is not None:
            new_index = {old: new for new, old in enumerate(order)}
            remap = new_index
            object_rows[:] = [object_rows[old] for old in order]
            object_tokens[:] = [object_tokens[old] for old in order]
            object_groups[:] = [object_groups[old] for old in order]
            object_node_ids[:] = list(range(len(order)))
            edge_sources[:] = [new_index[node] for node in edge_sources]
            edge_targets[:] = [new_index[node] for node in edge_targets]
            ref_nodes = [new_index[node] for node in ref_nodes]
    object_rows = frozen_v4._pad_rows(object_rows, frozen_v4.OBJECT_FEATURE_DIM, "object_features")
    edge_rows = frozen_v4._pad_rows(edge_rows, frozen_v4.EDGE_FEATURE_DIM, "edge_features")
    action_rows = frozen_v4._pad_rows(action_rows, frozen_v4.ACTION_FEATURE_DIM, "action_features")
    ref_rows = frozen_v4._pad_rows(ref_rows, frozen_v4.ACTION_REF_FEATURE_DIM, "action_ref_features")
    if not object_rows:
        object_rows, object_tokens, object_groups, object_node_ids = (
            [[0.0] * frozen_v4.OBJECT_FEATURE_DIM], [0], [0], [0])
    schema = v10._schema_v10(frozen_v4._schema(len(state), frozen_v4.OBJECT_FEATURE_DIM, frozen_v4.EDGE_FEATURE_DIM,
                                                frozen_v4.ACTION_FEATURE_DIM, frozen_v4.ACTION_REF_FEATURE_DIM))

    def longs(values: list[int]) -> torch.Tensor:
        return torch.tensor(values, dtype=torch.long) if values else torch.empty((0,), dtype=torch.long)

    def floats(values: list[list[float]], width: int) -> torch.Tensor:
        return (torch.tensor(values, dtype=torch.float32) if values
                else torch.empty((0, width), dtype=torch.float32))

    encoded = frozen_v4.EncodedDecision(
        schema=schema,
        state=torch.tensor(state, dtype=torch.float32),
        object_features=torch.tensor(object_rows, dtype=torch.float32),
        object_card_ids=torch.tensor(object_tokens, dtype=torch.long),
        object_groups=torch.tensor(object_groups, dtype=torch.long),
        object_node_ids=torch.tensor(object_node_ids, dtype=torch.long),
        edge_features=floats(edge_rows, frozen_v4.EDGE_FEATURE_DIM),
        edge_source_indices=longs(edge_sources),
        edge_target_indices=longs(edge_targets),
        action_features=torch.tensor(action_rows, dtype=torch.float32),
        action_ref_features=floats(ref_rows, frozen_v4.ACTION_REF_FEATURE_DIM),
        action_ref_card_ids=longs(ref_tokens),
        action_ref_action_indices=longs(ref_actions),
        action_ref_node_indices=longs(ref_nodes),
    )
    nodes = _NodesV12(trigger={position: remap.get(node, node) for position, node in trigger_nodes.items()},
                      remap=remap)
    return encoded, registry, nodes


def _encode_flat_v8(relaxed: dict[str, Any], raw: dict[str, Any], extension: dict[str, Any],
                    actions: list[dict[str, Any]], admission: _AdmissionV12, public_actions: list[dict[str, Any]],
                    face_down: list[tuple[dict[str, Any], int]],
                    ) -> tuple[Any, Any, dict[str, Any] | None, _NodesV12]:
    """features_v11.py's encoder (FlatV8) over V12's in-game path. Returns
    the decision, the node registry, the V4 observation (None for a pregame
    decision, which the frozen chain encodes) and the final nodes."""
    v10 = predecessor.predecessor
    base, london = v10._split_observation(relaxed)
    if london is not None:
        if admission != _AdmissionV12():
            raise FeatureSchemaError("a pregame decision carries no FlatV9 action coverage")
        return predecessor.encode_decision(relaxed, actions), None, None, _NodesV12(trigger={}, remap={})
    encoded, registry, nodes = _encode_in_game(base, raw, extension, actions, admission, public_actions, face_down)
    bits = torch.tensor(predecessor.include_bits(actions), dtype=torch.float32).reshape(-1, 1)
    if bits.shape[0] != encoded.action_features.shape[0]:
        raise FeatureSchemaError("one include bit per action row")
    refs = predecessor.pending_block_refs(base)
    pairing = (torch.tensor([[registry.resolve(blocker), registry.resolve(attacker)] for blocker, attacker in refs],
                            dtype=torch.long) if refs else torch.empty((0, 2), dtype=torch.long))
    fields = {name: getattr(encoded, name) for name in encoded.__dataclass_fields__ if name != "schema"}
    fields["action_features"] = torch.cat([encoded.action_features, bits], dim=1)
    return (predecessor.EncodedDecision(schema=predecessor._schema_v11(encoded.schema),
                                        pairing_node_indices=pairing, **fields), registry, base, nodes)


# -- S: stack-item targets (B17-B22) ----------------------------------------------

STACK_ITEM_KINDS = ("spell", "activated_ability", "triggered_ability")
_STACK_TARGET_KEYS = {"target_kind", "stack_item_id", "source", "controller", "kind"}


def _hidden_from(source: dict[str, Any], actor: str) -> bool:
    """A3 rule 2: a captured source in a library, or in a hand the actor
    does not own."""
    return source["zone"] == "Library" or (source["zone"] == "Hand" and source["owner"] != actor)


def _validate_stack_item_target(target: Any, stack: list[dict[str, Any]], path: tuple[str, ...],
                                below: int | None) -> None:
    """One StackItem target: its captured source, controller and kind, and,
    while live, the public entry it names (B16, B19). The transport
    ``stack_item_id`` never reaches a tensor."""
    if (not isinstance(target, dict) or not _STACK_TARGET_KEYS <= set(target)
            or set(target) - _STACK_TARGET_KEYS - {"stack_index"}
            or type(target["stack_item_id"]) is not int or not 1 <= target["stack_item_id"] <= frozen_v4.U64
            or target["controller"] not in frozen_v4.SEATS or target["kind"] not in STACK_ITEM_KINDS):
        raise FeatureSchemaError("a stack-item target requires its id, captured source, controller and kind")
    _validate_card_ref(target["source"], path + ("source",))
    captured = target["source"]
    if captured["controller"] != target["controller"]:
        raise FeatureSchemaError("a stack-item target's captured source has its entry's controller")
    if "stack_index" in target:
        index = target["stack_index"]
        if type(index) is not int or not 0 <= index < len(stack) or (below is not None and index >= below):
            raise FeatureSchemaError("a live stack-item target names an entry below its targeter")
        entry = stack[index]
        public = entry["source"]
        if (entry["stack_item_kind"] != target["kind"] or entry["controller"] != target["controller"]
                or any(public[key] != captured[key]
                       for key in ("arena_id", "zone_change_count", "owner", "controller", "zone"))):
            raise FeatureSchemaError("a live stack-item target's captured source is its entry's incarnation")


def _stack_targets(raw: dict[str, Any]) -> list[tuple[int, int, dict[str, Any]]]:
    """The validated StackItem slots of the stack rows, in (targeting index,
    slot) order."""
    stack = raw["projection"]["stack"]
    slots = []
    for index, item in enumerate(stack):
        for slot, target in enumerate(item["targets"]):
            if isinstance(target, dict) and target.get("target_kind") == "stack_item":
                _validate_stack_item_target(target, stack, ("observation", "projection", "stack", str(index),
                                                            "targets", str(slot)), index)
                slots.append((index, slot, target))
    return slots


def _is_stack_target_row(action: Any) -> bool:
    semantic = action.get("semantic") if isinstance(action, dict) else None
    return (isinstance(semantic, dict) and semantic.get("action_kind") == "choose_target"
            and isinstance(semantic.get("target"), dict) and semantic["target"].get("target_kind") == "stack_item")


class _RuleH:
    """V12's rule H rewrite and canonical order (B20, B22) over V7's tables.

    ``record_nodes`` maps each history record to its node after the rewrite:
    a hidden Stack or PendingEffect record's single detached node, every
    other record V7's node. The permutation puts the appended rows in Rust's
    key order: search rows, historical record nodes, then V9's B20 rows."""

    def __init__(self, base: dict[str, Any], stripped: dict[str, Any], registry: Any, tables: dict[str, list],
                 trigger_nodes: dict[int, int], active: bool) -> None:
        self.base = base
        self.actor = base["acting_player"]
        self.registry = registry
        self.tables = tables
        projection = base["projection"]
        self.stack = projection["stack"]
        records = base["extensions"]["historical_public_sources"]
        self.common = _common_row_count(stripped, isinstance(registry, _ByNameRegistry)) if active else 0
        self.search_nodes = []
        search = base["extensions"]["decision_local_library"]
        if search is not None:
            self.search_nodes = [registry.resolve(card["stable"]) for card in search["cards"]]
        self.created: list[int] = []
        self.record_nodes: dict[int, int] = {}
        self.moved: dict[int, tuple[int, int]] = {}
        original: list[int] = []
        for index, record in enumerate(records):
            context = record["context"]
            if context["kind"] == "pending_trigger":
                node = trigger_nodes[context["position"]]
            else:
                node = registry.resolve_historical_source_v7(record["source"])
            original.append(node)
            self.record_nodes[index] = node
        if not active:
            return
        for index, record in enumerate(records):
            context = record["context"]
            if context["kind"] == "pending_trigger" or not _hidden_from(record["source"], self.actor):
                continue
            old = original[index]
            fresh = (old >= self.common and tables["groups"][old] == frozen_v4._group_id("pending_context")
                     and old not in original[:index])
            if fresh:
                continue
            ordinal = context["stack_index"] if context["kind"] == "stack" else len(self.stack)
            row, token = frozen_v4._card_public_features(
                frozen_v4._blank_public_from_ref(record["source"], "pending"), self.actor, ordinal, "pending")
            node = self._append(row, token, "pending_context")
            self.created.append(node)
            self.record_nodes[index] = node
            self.moved[index] = (old, node)
            self._move_edges(index, context, old, node)

    def _append(self, row: list[float], token: int, group: str) -> int:
        tables = self.tables
        node = len(tables["rows"])
        tables["rows"].append(row)
        tables["tokens"].append(token)
        tables["groups"].append(frozen_v4._group_id(group))
        tables["node_ids"].append(node)
        return node

    def _move_edges(self, index: int, context: dict[str, Any], old: int, node: int) -> None:
        """Slots 3-6 (Python has no self relation): the entry's target and
        paid-cost edges, the record's subrole-35 edge, the Ward edges and the
        pending-effect source edge, each found by its role and orders."""
        roles = frozen_v4.EDGE_ROLES
        width = len(roles)
        pending_source = frozen_v4.CONTEXT_SUBROLE_IDS[("pending_effect", "source")]
        rows, sources, targets = self.tables["edge_rows"], self.tables["edge_sources"], self.tables["edge_targets"]
        entry = context.get("stack_index") if context["kind"] == "stack" else None
        for position, row in enumerate(rows):
            role = roles[max(range(width), key=lambda i: row[i])]
            primary, secondary, associated = (round(row[width + i] * 64.0) for i in range(3))
            if role in ("stack_target", "paid_cost") and entry is not None and primary == entry:
                sources[position] = node
            elif role == "pending_context" and secondary == 35 and primary == index:
                sources[position] = targets[position] = node
            elif role == "pending_context" and secondary in (36, 37):
                if entry is not None and primary == entry:
                    targets[position] = node
                if (secondary == 37 and entry is not None and associated == entry) or (
                        secondary == 36 and context["kind"] == "pending_effect"):
                    sources[position] = node
            elif (role == "pending_context" and secondary == pending_source and context["kind"] == "pending_effect"
                  and sources[position] == old):
                sources[position] = targets[position] = node

    def stack_source_node(self, index: int) -> int:
        """The node of stack entry ``index``'s source: a spell's own row, or a
        nonspell entry's record node."""
        item = self.stack[index]
        if item["stack_item_kind"] == "spell":
            return self.registry.resolve(item["source"])
        return self.context_node({"kind": "stack", "stack_index": index})

    def context_node(self, context: dict[str, Any]) -> int:
        for index, record in enumerate(self.base["extensions"]["historical_public_sources"]):
            if record["context"] == context:
                return self.record_nodes[index]
        raise FeatureSchemaError("source lacks its exact declared historical context")

    def permutation(self, total: int, v9_rows: list[int]) -> list[int] | None:
        """The canonical node order as a list of old node indices, or None
        when it is already V7's order."""
        order = list(range(self.common))
        placed = set(order)

        def place(node: int) -> None:
            if node >= self.common and node not in placed:
                placed.add(node)
                order.append(node)

        for node in self.search_nodes:
            place(node)
        for index in range(len(self.record_nodes)):
            place(self.record_nodes[index])
        for node in v9_rows:
            place(node)
        if len(order) != total:
            raise FeatureSchemaError("every appended row sits at a canonical key")
        return None if order == list(range(total)) else order


def _common_row_count(observation: dict[str, Any], by_name: bool) -> int:
    """How many rows features_v7.py's ``_objects`` registers before the
    search and history rows: the common rows Rust sorts by group and
    ordinal."""
    actor = observation["acting_player"]
    p = observation["projection"]
    registry = (_ByNameRegistry if by_name else frozen_v4._NodeRegistry)(actor, p["turn"])
    for i, card in enumerate(observation["own_hand"]):
        registry.add_card(frozen_v4._blank_public_from_ref(card["stable"]), "self_hand", i, "card")
    seat_order = [actor, "p1" if actor == "p0" else "p0"]
    for seat in seat_order:
        group = "known_library_self" if seat == actor else "known_library_opponent"
        for entry in observation["known_library_cards"][frozen_v4.SEATS.index(seat)]:
            registry.add_card(frozen_v4._blank_public_from_ref(entry["card"]["stable"]), group, entry["position"],
                              "known_library")
    for seat in seat_order:
        group = "known_hand_self" if seat == actor else "known_hand_opponent"
        for order, card in enumerate(observation["known_hand_cards"][frozen_v4.SEATS.index(seat)]):
            registry.add_card(frozen_v4._blank_public_from_ref(card["stable"]), group, order, "known_hand")
    for zone, own, other in (("battlefield", "self_battlefield", "opponent_battlefield"),
                             ("graveyards", "self_graveyard", "opponent_graveyard")):
        for seat in seat_order:
            for i, card in enumerate(p[zone][frozen_v4.SEATS.index(seat)]):
                registry.add_card(card, own if seat == actor else other, i)
    for i, card in enumerate(p["exile"]):
        registry.add_card(card, "exile", i)
    for i, item in enumerate(p["stack"]):
        if item["stack_item_kind"] == "spell":
            registry.add_historical_stack_source_node(item["source"], i)
    order = 0
    for item in p["stack"]:
        for target in item["targets"]:
            if target["target_kind"] == "object":
                registry.add_historical_stack_target_node(target["object"], order)
                order += 1
    order = 0
    for item in p["stack"]:
        for paid in item["paid_cost_refs"]:
            registry.add_historical_ref_node(paid, order)
            order += 1
    order = 0
    for key, spec, path in frozen_v4.PENDING_CONTEXT_ROOTS:
        for ref_path, ref in frozen_v4._context_refs_with_paths_v7(p["engine_context"][key], spec, path):
            if ref_path in frozen_v4.DETACHED_CONTEXT_REF_ALLOWLIST:
                registry.resolve_context_ref_node(ref, "pending_context", order, "pending", ref_path)
            order += 1
    return len(registry.rows)


def _check_record_card(public: dict[str, Any], node: int, tables: dict[str, list], error: str) -> None:
    """The card on a reference to a Stack or PendingEffect record's source.

    A looker's row of a face-down source carries the card it knows. Where the
    record shares the permanent's row, native gives the reference the
    permanent's ordinary action object, with the same card (``flat_action_v4.rs``
    ``names_own_face_down_permanent_v4``). A record made under another
    controller has a row of its own, its action object keeps the public card,
    and the scorer refuses a card that differs from its row's
    (``InvalidReference``)."""
    if (tables["groups"][node] == frozen_v4._group_id("pending_context")
            and frozen_v4._card_token(public) != tables["tokens"][node]):
        raise FeatureSchemaError(error)


def _stack_target_row(action: dict[str, Any], actor: str, registry: Any, base: dict[str, Any],
                      rule_h: _RuleH, raw: dict[str, Any],
                      ) -> tuple[list[float], list[list[float]], list[int], list[int]]:
    """B17, B18: ChooseTarget with target kind 3. The TargetObject
    reference is the targeted entry's public source, bound to the entry's own
    node (a hidden source's detached node under rule H); number is the
    targeted index, mode_index its kind of three, and the value column marks
    a captured card that differs from the public one. A looker targeting an
    entry whose face-down source it knows reads that card on the reference and
    on the row (``_check_record_card``)."""
    semantic = action["semantic"]
    target = semantic["target"]
    index = target["stack_index"]
    public = base["projection"]["stack"][index]["source"]
    captured = target["source"]
    differs = captured["card_db_id"] != public["card_db_id"]
    target_node = rule_h.stack_source_node(index)
    _check_record_card(raw["projection"]["stack"][index]["source"], target_node, rule_h.tables,
                       STACK_TARGET_CARD_ERROR)
    pseudo = {"action_kind": "choose_target", "actor": semantic["actor"], "source": semantic["source"],
              "target": {"target_kind": "object"}, "remaining": semantic["remaining"],
              "mode_index": STACK_ITEM_KINDS.index(target["kind"]), "mode_count": 3, "number": index,
              "value": differs}
    canonical = {"action_kind": "choose_target", "actor": "self",
                 "source": _canonical_card(semantic["source"], actor), "remaining": semantic["remaining"],
                 "target": {"controller": _relative(target["controller"], actor), "kind": target["kind"],
                            "public_source_differs": differs, "source": _canonical_card(captured, actor),
                            "stack_index": index, "target_kind": "stack_item"}}
    rows, tokens, nodes = [], [], []
    for role, ref, node in (("source", semantic["source"], registry.resolve(semantic["source"])),
                            ("target_object", public, target_node)):
        row, token = frozen_v4._action_ref_row(role, 0, ref, actor, 0)
        rows.append(row)
        tokens.append(token)
        nodes.append(node)
    return _hashed_row(_action_columns(pseudo, actor), canonical), rows, tokens, nodes


def _linkable_node(raw: dict[str, Any], registry: Any, captured: dict[str, Any],
                   face_down: list[tuple[dict[str, Any], int]]) -> int | None:
    """B20 visible sources: a public card row of the exact incarnation, or one
    of the actor's own hand rows."""
    projection = raw["projection"]
    cards = [card["stable"] for zone in projection["battlefield"] + projection["graveyards"] + [projection["exile"]]
             for card in zone] + [card["stable"] for card in raw["own_hand"]]
    return registry.resolve(_with_granted_cards(captured, face_down)) if captured in cards else None


def _stack_target_edges(raw: dict[str, Any], registry: Any, rule_h: _RuleH,
                        face_down: list[tuple[dict[str, Any], int]],
                        ) -> tuple[list[tuple[list[float], int, int]], list[int]]:
    """B19, B20: one StackTarget edge per StackItem slot, and the appended
    detached rows of departed or divergent captured sources."""
    actor = raw["acting_player"]
    # Both references come from the public stack. Rule H resolves the selected
    # entry's source to the encoded node, which carries the looker's card token.
    stack = raw["projection"]["stack"]
    edges, appended_rows = [], []
    appended: dict[int, int] = {}
    for targeting, slot, target in _stack_targets(raw):
        captured = target["source"]
        live = "stack_index" in target
        hidden = _hidden_from(captured, actor)
        differs = live and stack[target["stack_index"]]["source"]["card_db_id"] != captured["card_db_id"]
        if live and (hidden or not differs):
            node = rule_h.stack_source_node(target["stack_index"])
        else:
            node = None if hidden else _linkable_node(raw, registry, captured, face_down)
            if node is None:
                node = appended.get(target["stack_item_id"])
            if node is None:
                row, token = frozen_v4._card_public_features(
                    frozen_v4._blank_public_from_ref(captured, "target"), actor, targeting * 65536 + slot, "target")
                node = rule_h._append(row, token, "stack_target")
                appended[target["stack_item_id"]] = node
                appended_rows.append(node)
        kind = [0.0, 0.0, 0.0]
        kind[STACK_ITEM_KINDS.index(target["kind"])] = 1.0
        extra = [1.0, float(live)] + kind + [float(target["controller"] == actor),
                                              float(target["controller"] != actor), float(differs)]
        edges.append((frozen_v4._edge_row("stack_target", targeting, slot,
                                          target["stack_index"] + 1 if live else 0, extra),
                      rule_h.stack_source_node(targeting), node))
    return edges, appended_rows


# -- B33: staged trigger ordering, ported from features_v13.py ---------------------
#
# The staged rows below are features_v13.py's, unchanged except for their
# references (design v8 B33): V12 encodes a staged trigger-order menu exactly
# as V13 does. V13 keeps its own copy and fingerprints V12.

STAGED_NEXT = "choose_trigger_order_next"
STAGED_MAX_OCCURRENCES = 0xFFFF
STAGED_PERMUTATION_CAP = 7
STAGED_KNOWN_SOURCES = "staged_trigger_order_known_sources"

_KNOWN_SOURCE_ROW_v13 = frozen_v4.ObjectSpec({
    "position": frozen_v4.I(frozen_v4.OPERATIONAL_ONLY, maximum=frozen_v4.U32),
    "source": frozen_v4.CARD_STABLE_REF,
})

_STAGED_ROW_v13 = frozen_v4.ObjectSpec({
    "schema_version": frozen_v4.I(frozen_v4.OPERATIONAL_ONLY, maximum=frozen_v4.U32),
    "selected_index": frozen_v4.I(frozen_v4.OPERATIONAL_ONLY, maximum=frozen_v4.U32),
    "stable_id": frozen_v4.S(frozen_v4.FORBIDDEN),
    "display_text": frozen_v4.Opt(frozen_v4.S(frozen_v4.FORBIDDEN), frozen_v4.FORBIDDEN),
    "semantic": frozen_v4.ObjectSpec({
        "action_kind": frozen_v4.E([STAGED_NEXT]),
        "actor": frozen_v4.Seat(),
        "source": frozen_v4.CARD_STABLE_REF,
        "trigger_index": frozen_v4.I(frozen_v4.MODEL_INPUT, maximum=STAGED_MAX_OCCURRENCES),
        "ordered_prefix": frozen_v4.ListSpec(frozen_v4.I(frozen_v4.OPERATIONAL_ONLY, maximum=STAGED_MAX_OCCURRENCES)),
        "pending_count": frozen_v4.I(frozen_v4.MODEL_INPUT, minimum=STAGED_PERMUTATION_CAP + 1,
                                maximum=STAGED_MAX_OCCURRENCES),
    }),
})


def _pending_trigger_sources_v13(observation: dict[str, Any]) -> dict[int, dict[str, Any]]:
    """Validate the producer's frozen records without treating them as live cards."""
    records = observation["extensions"]["historical_public_sources"]
    frozen_v4.ListSpec(frozen_v4.HISTORICAL_PUBLIC_SOURCE_V7).validate(
        records, ("observation", "extensions", "historical_public_sources"),
    )
    pending = observation["projection"]["engine_context"]["pending_triggers"]
    actor = observation["acting_player"]
    hidden = {}
    previous = -1
    for record in records:
        context = record["context"]
        if context["kind"] != "pending_trigger":
            if hidden:
                raise FeatureSchemaError("pending trigger source records must follow other history contexts")
            continue
        position = context["position"]
        if (position <= previous or position >= len(pending)
                or pending[position]["controller"] != actor or pending[position]["source"] is not None
                or pending[position]["trigger_kind"] != record["stack_item_kind"]):
            raise FeatureSchemaError("invalid historical pending trigger source position")
        hidden[position] = record["source"]
        previous = position
    return hidden


def _validate_frozen_trigger_incarnations_v13(
    observation: dict[str, Any], hidden: dict[int, dict[str, Any]],
) -> None:
    identities = {frozen_v4._stable_key(ref): frozen_v4._historical_stack_target_identity(ref)
                  for ref in hidden.values()}
    # Include all frozen records and observed references, even in fields the
    # predecessor strips. Controller is mutable within one incarnation.
    for ref in frozen_v4._iter_card_refs(observation):
        expected = identities.get(frozen_v4._stable_key(ref))
        if expected is not None and expected != frozen_v4._historical_stack_target_identity(ref):
            raise FeatureSchemaError("frozen trigger source changes immutable facts of the same incarnation")


def _staged_menu_v13(
    observation: dict[str, Any], actions: list[dict[str, Any]], hidden: dict[int, dict[str, Any]],
) -> tuple[str, int, list[int], list[dict[str, Any]]]:
    for row in actions:
        _STAGED_ROW_v13.validate(row, ("legal_action",))
    actor = observation["acting_player"]
    first = actions[0]["semantic"]
    count = first["pending_count"]
    prefix = first["ordered_prefix"]
    chosen = set(prefix)
    if (len(chosen) != len(prefix) or any(index >= count for index in prefix)
            or len(prefix) >= count):
        raise FeatureSchemaError("invalid staged trigger-order prefix")
    substeps = (observation["substep_index"], observation["substep_count"])
    if any(type(value) is not int for value in substeps) or substeps != (len(prefix), count):
        raise FeatureSchemaError("staged trigger-order prefix does not match its decision")
    projection = observation["projection"]
    engine = projection["engine_context"]
    group = []
    for pending in engine["pending_triggers"]:
        if pending["controller"] != actor:
            break
        group.append(pending)
    if engine["current_stage"] != "pending_triggers" or len(group) != count:
        raise FeatureSchemaError("staged trigger order lost its pending occurrence group")
    known = _known_trigger_sources_v13(observation, group, hidden)
    sources = []
    for index, pending in enumerate(group):
        source = hidden.get(index, known.get(index, pending["source"]))
        if source is None:
            raise FeatureSchemaError("staged trigger order requires each occurrence's exact source record")
        sources.append(source)
    unchosen = [index for index in range(count) if index not in chosen]
    if len(actions) != len(unchosen):
        raise FeatureSchemaError("staged trigger-order menu does not cover the remaining occurrences")
    ids = set()
    for selected, (action, occurrence) in enumerate(zip(actions, unchosen)):
        semantic = action["semantic"]
        stable_id = action["stable_id"]
        if (action["schema_version"] != 5 or action["selected_index"] != selected
                or not stable_id.startswith("legal-action-v5:") or stable_id in ids
                or semantic["actor"] != actor or semantic["pending_count"] != count
                or semantic["ordered_prefix"] != prefix or semantic["trigger_index"] != occurrence
                or semantic["source"] != sources[occurrence]):
            raise FeatureSchemaError("staged trigger-order action disagrees with its exact prefix or occurrence")
        ids.add(stable_id)
    return actor, count, prefix, sources


def _known_trigger_sources_v13(
    observation: dict[str, Any], group: list[dict[str, Any]], hidden: dict[int, dict[str, Any]],
) -> dict[int, dict[str, Any]]:
    records = observation["extensions"].get(STAGED_KNOWN_SOURCES, [])
    frozen_v4.ListSpec(_KNOWN_SOURCE_ROW_v13).validate(records, ("observation", "extensions", STAGED_KNOWN_SOURCES))
    library = [card["card"]["stable"] for seat in observation["known_library_cards"] for card in seat]
    opponent = 1 if observation["acting_player"] == "p0" else 0
    hand = [card["stable"] for card in observation["known_hand_cards"][opponent]]
    known = {}
    previous = -1
    for record in records:
        position = record["position"]
        source = record["source"]
        authorized = ((source["zone"] == "Library" and source in library)
                      or (source["zone"] == "Hand" and source in hand))
        if (position <= previous or position >= len(group) or position in hidden
                or group[position]["source"] is not None or not authorized):
            raise FeatureSchemaError("invalid known staged trigger source binding")
        known[position] = source
        previous = position
    return known


def _encode_staged_v13(observation: dict[str, Any], actions: list[dict[str, Any]]) -> EncodedDecision:
    hidden = _pending_trigger_sources_v13(observation)
    actor, count, prefix, sources = _staged_menu_v13(observation, actions, hidden)
    if hidden:
        _validate_frozen_trigger_incarnations_v13(observation, hidden)
    length = len(prefix)
    # The predecessor's presentation check knows only one-step surface menus.
    # Substeps are operational fields. Use its unchanged state/object encoder
    # and the nonselectable pass prototype for the inherited action defaults.
    state_input = {**observation, "substep_index": 0, "substep_count": 1}
    # The PendingTrigger{p} records stay: V12's in-game path encodes them
    # (B6, B22) at their canonical place, before the V9 additions' rows and
    # edges, exactly as Rust does.
    state_input["extensions"] = {key: value for key, value in observation["extensions"].items()
                                 if key != STAGED_KNOWN_SOURCES}
    proto = {"schema_version": 5, "selected_index": 0, "stable_id": "legal-action-v5:prototype",
             "display_text": None,
             "semantic": {"action_kind": "pass", "actor": actor}}
    encoded, registry, nodes = _encode_unstaged_nodes(state_input, [proto])
    if registry is None:
        raise FeatureSchemaError("staged trigger order must be an in-game decision")
    hidden_nodes = nodes.trigger
    if set(hidden_nodes) != set(hidden):
        raise FeatureSchemaError("staged trigger order lost a pending trigger source record")
    features = encoded.action_features.repeat(len(actions), 1)
    features[:, 0] = 0.0
    features[:, 26] = 1.0
    features[:, 49] = min(255, count - length) / 8.0
    features[:, 53] = count / 16.0
    features[:, 61:63] = 1 / 16.0
    features[:, 63] = length / 16.0
    ref_rows, ref_tokens, ref_nodes = [], [], []
    for row, action in enumerate(actions):
        semantic = action["semantic"]
        occurrence = semantic["trigger_index"]
        # A looker's face-down source carries the card it knows, as native's
        # ordinary action object (B41) and the object rows (B42) do (round 7,
        # finding 2); the menu itself names the public sentinel.
        source = _with_granted_cards(sources[occurrence], nodes.grants)
        features[row, 52] = occurrence / 16.0
        canonical_source = {key: source[key] for key in ("card_db_id", "owner", "controller", "zone")}
        for seat in ("owner", "controller"):
            canonical_source[seat] = frozen_v4._relative_seat(canonical_source[seat], actor)
        canonical = {"semantic": {"action_kind": STAGED_NEXT, "actor": "self", "source": canonical_source,
                                  "trigger_index": occurrence, "ordered_count": length,
                                  "pending_count": count}}
        start = frozen_v4.ACTION_FEATURE_DIM - frozen_v4.ACTION_HASH_DIM
        features[row, start:frozen_v4.ACTION_FEATURE_DIM] = torch.tensor(
            frozen_v4._digest_features("legal-action", canonical, frozen_v4.ACTION_HASH_DIM), dtype=torch.float32)
        ref, token = frozen_v4._action_ref_row("pending_sources", occurrence, source, actor, length)
        ref_rows.append(ref)
        ref_tokens.append(token)
        ref_nodes.append(hidden_nodes[occurrence] if occurrence in hidden_nodes
                         else nodes.final(registry.resolve(source)))
    return replace(encoded, action_features=features,
                   action_ref_features=torch.tensor(ref_rows, dtype=torch.float32),
                   action_ref_card_ids=torch.tensor(ref_tokens, dtype=torch.long),
                   action_ref_action_indices=torch.arange(len(actions), dtype=torch.long),
                   action_ref_node_indices=torch.tensor(ref_nodes, dtype=torch.long))


# -- B26: the validator copy -------------------------------------------------------
#
# features_v7.py's _validate_extensions_v7, _validate_engine_context,
# _validate_engine_surface_tuple and _validate_observation_semantics, generated
# by rewriting each frozen global to frozen_v4, with exactly the enumerated
# exceptions (a)-(f) of design v8 B26 and ruling B-F, each marked where it
# applies. Every other check and message is the frozen one.


def _validate_extensions_v12(observation: dict[str, Any], admission: _AdmissionV12) -> None:
    """V7's ``_validate_extensions_v7`` with the B26 exceptions (d), (e) and (f)."""
    if observation["schema_version"] != 6:
        raise FeatureSchemaError("observation schema mismatch")
    ext = observation["extensions"]
    actor = observation["acting_player"]
    projection = observation["projection"]
    engine = projection["engine_context"]
    stack = projection["stack"]

    def validate_ward(payment: dict[str, Any], source: dict[str, Any]) -> None:
        index = payment["targeting_stack_index"]
        if index >= len(stack) or stack[index]["controller"] != payment["payer"]:
            raise FeatureSchemaError("Ward payment must bind its exact public targeter's controller")
        if not any(target["target_kind"] == "object"
                   and frozen_v4._stable_key(target["object"]) == frozen_v4._stable_key(source)
                   for target in stack[index]["targets"]):
            raise FeatureSchemaError("Ward targeter must target the Ward source incarnation")

    ward = ext.get("pending_ward_payment")
    if ward is not None:
        pending = engine["pending_effect"]
        choice = pending["choice"] if pending is not None else None
        if (engine["current_stage"] != "pending_effect" or pending is None
                or pending["source"] is None or choice is None
                or choice["choice_kind"] != "boolean" or choice["purpose"] != "pay_cost"
                or choice["player"] != ward["payer"] or ward["payer"] != actor):
            raise FeatureSchemaError("pending Ward requires the acting payer's boolean payment choice")
        validate_ward(ward, pending["source"])
    previous_ward_index = -1
    for queued in ext.get("queued_ward_payments", []):
        index = queued["stack_index"]
        if (index <= previous_ward_index or index >= len(stack)
                or stack[index]["stack_item_kind"] != "triggered_ability"
                or queued["payment"]["targeting_stack_index"] >= index):
            raise FeatureSchemaError("queued Ward requires unique ascending triggered stack contexts above the targeter")
        previous_ward_index = index
        validate_ward(queued["payment"], stack[index]["source"])
    cost = ext["pending_cast_object_cost"]
    pending_cast = engine["pending_cast"]
    pending_chosen = ext["pending_chosen_creature_cost"]
    if pending_chosen is not None:
        if (pending_cast is None or engine["current_stage"] != "pending_cast"
                or pending_chosen["controller"] != actor
                or pending_chosen["controller"] != pending_cast["controller"]
                or pending_chosen["source"] != pending_cast["source"]):
            raise FeatureSchemaError("pending chosen-creature branch requires the acting controller's exact pending source")
    previous_index = -1
    for record in ext["finalized_chosen_creature_costs"]:
        index = record["stack_index"]
        if index <= previous_index or index >= len(projection["stack"]):
            raise FeatureSchemaError("chosen-creature records require unique ascending public stack indices")
        previous_index = index
        item = projection["stack"][index]
        if (item["stack_item_kind"] != "spell" or item["source"] != record["source"]
                or item["paid_cost_refs"] != [record["chosen"]]
                or record["chosen"]["zone"] not in {"Battlefield", "Hand"}):
            raise FeatureSchemaError("chosen-creature power requires its exact visible paid-cost reference and spell")
    if pending_cast is not None:
        matching_spells = [item for item in projection["stack"]
                           if item["source"] == pending_cast["source"] and item["stack_item_kind"] == "spell"]
        if matching_spells and ((matching_spells[-1]["cast_method"] == "escape") != (cost is not None)):
            raise FeatureSchemaError("Escape extension must agree with any matching public spell cast method")
    if cost is not None:
        if pending_cast is None or engine["current_stage"] != "pending_cast":
            raise FeatureSchemaError("object cost requires an active pending cast")
        if cost["cast_method"] != "escape" or cost["cost_kind"] != "ExileFromGraveyard":
            raise FeatureSchemaError("V7 object cost currently declares only Escape graveyard exile")
        if cost["source"] != pending_cast["source"] or cost["controller"] != pending_cast["controller"]:
            raise FeatureSchemaError("object cost must bind the pending cast source and controller")
        if cost["controller"] != actor or pending_cast["origin_zone"] != "Graveyard":
            raise FeatureSchemaError("Escape cost must belong to the actor and originate in Graveyard")
        if pending_cast["is_flashback"] or pending_cast["sacrifice_chosen"]:
            raise FeatureSchemaError("Escape cannot reinterpret legacy flashback or sacrifice fields")
        if cost["source"]["zone"] != "Stack" or cost["source"]["owner"] != actor:
            raise FeatureSchemaError("announced Escape source must be actor-owned on Stack")
        if cost["required_count"] == 0 or cost["required_count"] != len(cost["selected"]) + cost["remaining_count"]:
            raise FeatureSchemaError("Escape required count must equal selected plus remaining")
        own_graveyard = {frozen_v4._stable_key(card["stable"]): card["stable"]
                         for card in projection["graveyards"][frozen_v4.SEATS.index(actor)]}
        selected_keys = [frozen_v4._stable_key(ref) for ref in cost["selected"]]
        if len(selected_keys) != len(set(selected_keys)):
            raise FeatureSchemaError("Escape selection prefix must not repeat cards")
        for ref in cost["selected"]:
            if (ref["arena_id"] == cost["source"]["arena_id"] or ref["owner"] != actor
                    or ref["zone"] != "Graveyard" or own_graveyard.get(frozen_v4._stable_key(ref)) != ref):
                raise FeatureSchemaError("Escape selected cost must be another visible own graveyard card")

    records = ext["historical_public_sources"]
    # (f) PendingTrigger{p} records (B6), validated as features_v13.py
    # validates them, after every other context. Their sources are hidden
    # by construction and bind only to their own detached rows.
    _pending_trigger_records_v12(observation)
    records = [record for record in records if record["context"]["kind"] != "pending_trigger"]
    contexts: list[int] = []
    for record in records:
        context, source = record["context"], record["source"]
        kind = record["stack_item_kind"]
        if source["zone"] == "Library":
            # (e) On a decision A4 admits for S only, for binding by rule H:
            # the context checks below require the record to equal its public
            # stack row's or pending effect's source.
            if not admission.stack_targets:
                raise FeatureSchemaError("historical public source cannot grant hidden library authority")
        if source["zone"] == "Hand" and kind != "activated_ability":
            # (d) B29: a revealed Miracle's trigger. The context checks below
            # require the record to equal its public stack row's or pending
            # effect's source, which the actor already sees.
            if kind != "triggered_ability":
                raise FeatureSchemaError("historical Hand source requires announced activated ability provenance")
        if kind == "spell" and source["zone"] != "Stack":
            raise FeatureSchemaError("historical spell source must retain Stack provenance")
        if context["kind"] == "stack":
            index = context["stack_index"]
            if index >= len(projection["stack"]):
                raise FeatureSchemaError("historical source stack context is out of bounds")
            item = projection["stack"][index]
            if kind == "spell" or source != item["source"] or kind != item["stack_item_kind"]:
                raise FeatureSchemaError("historical source must match its exact nonspell public stack item")
            if source["controller"] != item["controller"]:
                raise FeatureSchemaError("historical source controller must match its stack item")
            contexts.append(index)
        else:
            pending = engine["pending_effect"]
            if pending is None or source != pending["source"] or source["controller"] != pending["controller"]:
                raise FeatureSchemaError("historical pending source must match its exact resolving context")
            contexts.append(len(projection["stack"]))
    if contexts != sorted(set(contexts)):
        raise FeatureSchemaError("historical public source contexts must be ordered and unique")
    expected_stack = [index for index, item in enumerate(projection["stack"])
                      if item["stack_item_kind"] != "spell"]
    expected = expected_stack + ([len(projection["stack"])] if engine["pending_effect"] is not None else [])
    if contexts != expected:
        raise FeatureSchemaError("V7 requires each nonspell stack and pending effect historical source record")

    search = ext["decision_local_library"]
    pending = engine["pending_effect"]
    choice = None if pending is None else pending["choice"]
    is_search = choice is not None and choice["choice_kind"] == "targets" and choice["purpose"] == "search_result"
    # (c) B31: a Cube Eternal selection (Doomsday's pile, the Cube tutors)
    # projects card_selection; its decision-local library is the library part
    # of the target union, and its graveyard targets are public and follow it.
    selection = (search is not None and choice is not None and choice["choice_kind"] == "targets"
                 and choice["purpose"] == "card_selection")
    copy_entry = admission.copy_entry
    if copy_entry is not None and search is not None and not is_search and not selection:
        # (j) B38, B39: an admitted copy entry's Tinker entrant, a card of
        # the chooser's own library it does not know, is its one-card
        # decision-local library, with no active search.
        known = [entry["card"]["stable"]
                 for entry in observation["known_library_cards"][frozen_v4.SEATS.index(actor)]]
        entrant = copy_entry["entrant"]
        if (pending is not None or search["chooser"] != actor or search["library_owner"] != actor
                or [card["stable"] for card in search["cards"]] != [entrant]
                or entrant["zone"] != "Library" or entrant["owner"] != actor or entrant in known):
            raise FeatureSchemaError("a copy entry's decision-local library is exactly its unknown "
                                     "library entrant")
        search = None
    elif is_search != (search is not None) and not selection:
        raise FeatureSchemaError("decision-local library must exist exactly for an active search-result choice")
    if search is not None:
        if search["chooser"] != actor or choice["player"] != actor:
            raise FeatureSchemaError("only the active search chooser receives decision-local library cards")
        if search["library_owner"] != actor:
            raise FeatureSchemaError("the current V7 search contract supports only the chooser's own library")
        refs = [card["stable"] for card in search["cards"]]
        keys = [frozen_v4._stable_key(ref) for ref in refs]
        if len(keys) != len(set(keys)):
            raise FeatureSchemaError("decision-local library repeats a physical card")
        by_key = dict(zip(keys, refs))
        targets = choice["selected_targets"] + choice["legal_targets"]
        if any(target["target_kind"] != "object" for target in targets):
            raise FeatureSchemaError("search-result targets must be library objects")
        target_refs = [target["object"] for target in targets]
        legal_library = choice["legal_targets"]
        if selection:
            own_graveyard = [card["stable"] for card in projection["graveyards"][frozen_v4.SEATS.index(actor)]]
            public = [ref for ref in target_refs if ref["zone"] == "Graveyard"]
            if any(ref not in own_graveyard for ref in public):
                raise FeatureSchemaError("a selection's graveyard targets are the chooser's public graveyard cards")
            zones = [target["object"]["zone"] for target in choice["legal_targets"]]
            if zones != sorted(zones, key=lambda zone: zone == "Graveyard"):
                raise FeatureSchemaError("a selection's graveyard targets follow its library targets")
            target_refs = [ref for ref in target_refs if ref["zone"] != "Graveyard"]
            legal_library = [target for target in choice["legal_targets"]
                             if target["object"]["zone"] != "Graveyard"]
        if by_key != {frozen_v4._stable_key(ref): ref for ref in target_refs}:
            raise FeatureSchemaError("decision-local library must equal the selected and legal target union")
        if any(ref["zone"] != "Library" or ref["owner"] != search["library_owner"] for ref in refs):
            raise FeatureSchemaError("decision-local cards must belong to the searched library")
        if len(refs) > projection["library_counts"][frozen_v4.SEATS.index(search["library_owner"])]:
            raise FeatureSchemaError("decision-local library exceeds visible library count")
        classes = [frozen_v4.visible_library_card_key_v7(ref) for ref in refs]
        legal_classes = [frozen_v4.visible_library_card_key_v7(target["object"]) for target in legal_library]
        if classes != sorted(classes) or legal_classes != sorted(legal_classes):
            raise FeatureSchemaError("V7 search cards and legal targets require canonical visible class order")
        selected_rank = {frozen_v4._stable_key(target["object"]): index for index, target in enumerate(choice["selected_targets"])}
        class_roles = [(frozen_v4.visible_library_card_key_v7(ref), selected_rank.get(frozen_v4._stable_key(ref), frozen_v4.U64)) for ref in refs]
        if class_roles != sorted(class_roles):
            raise FeatureSchemaError("V7 search copies require selected prefix order before unselected copies within each class")
        known = {frozen_v4._stable_key(entry["card"]["stable"]): entry["position"]
                 for entry in observation["known_library_cards"][frozen_v4.SEATS.index(search["library_owner"])]}
        if selection and all(frozen_v4._stable_key(ref) in known for ref in refs):
            # B31: Rust builds a selection's decision-local library only when
            # it names a library card the chooser does not know.
            raise FeatureSchemaError("a selection's decision-local library names an unknown library card")
        if selection or admission.search_tie:
            # B20's search tie rule and B31 (B-A1): inside a visible class and
            # selection rank, the chooser's known library cards come first, by
            # known position, in the library list and the projected legal
            # targets alike; the selected targets keep their pick order.
            def tie(ref: dict[str, Any]) -> int:
                return known.get(frozen_v4._stable_key(ref), frozen_v4.U32)

            tied = [role + (tie(ref),) for role, ref in zip(class_roles, refs)]
            legal_tied = [(frozen_v4.visible_library_card_key_v7(target["object"]), tie(target["object"]))
                          for target in legal_library]
            if tied != sorted(tied) or legal_tied != sorted(legal_tied):
                raise FeatureSchemaError("a tied visible class lists the chooser's known library cards first, "
                                         "by known position")


def _validate_engine_context_v12(
    engine: dict[str, Any], actor: str, stack: list[dict[str, Any]], extensions: dict[str, Any],
    admission: _AdmissionV12,
) -> None:
    """V7's ``_validate_engine_context`` with the B26 exceptions (a) and (b),
    (k), a pending effect beside waiting pending triggers, and (l), the
    optional cost to return a permanent (issue 1606)."""
    pending_keys = (
        "pending_cast",
        "pending_activation",
        "pending_discard",
        "pending_optional_cost",
        "pending_optional_cost_sacrifice",
        "pending_spell_copy",
        "pending_effect",
        "pending_triggers",
    )
    rust_stage_order = pending_keys
    present = []
    for key in rust_stage_order:
        if key == "pending_triggers":
            if engine[key]:
                present.append(key)
        elif engine[key] is not None:
            present.append(key)
    stage = engine["current_stage"]
    if admission.legend is not None:
        # (b) B13: Rust reports the legend checkpoint as pending_triggers,
        # with or without waiting triggers (rl.rs, the legend stage).
        if stage != "pending_triggers" or present not in ([], ["pending_triggers"]):
            raise FeatureSchemaError("the legend checkpoint requires the pending_triggers stage alone")
    elif stage in ("priority", "halted"):
        if present:
            raise FeatureSchemaError("engine priority/halted stage cannot carry pending contexts")
    else:
        expected_stage = present[0] if present else None
        if expected_stage != stage:
            raise FeatureSchemaError("engine current_stage does not match Rust pending-context priority")
        extras = present[1:]
        allowed_extras = {
            "pending_cast": {(), ("pending_discard",)},
            "pending_activation": {(), ("pending_discard",)},
            "pending_discard": {(), ("pending_triggers",)},
            "pending_optional_cost": {()},
            "pending_optional_cost_sacrifice": {()},
            "pending_spell_copy": {()},
            # (k) Rust's engine resolves an effect while triggers wait
            # (Brainstorm's put-back beside a drawn card's miracle trigger,
            # Flash's choice beside the entering creature's triggers) and the
            # native encoder encodes it; V7 permits the effect alone
            # (mtg-kernel/mtg-kernel#1111).
            "pending_effect": {(), ("pending_triggers",)},
            "pending_triggers": {()},
        }
        if tuple(extras) not in allowed_extras[stage]:
            raise FeatureSchemaError("engine pending contexts do not match a permitted Rust coexistence shape")
        if extras == ["pending_discard"]:
            expected_resume = "finish_cast" if stage == "pending_cast" else "finish_activation"
            if engine["pending_discard"]["resume_stage"] != expected_resume:
                raise FeatureSchemaError("pending_discard resume_stage does not match paused engine context")

    pending_cast = engine["pending_cast"]
    if pending_cast is not None:
        source = frozen_v4._require_ref_zone(pending_cast["source"], "pending_cast.source", ("Stack",))
        frozen_v4._require_ref_controller(source, pending_cast["controller"], "pending_cast.source")
    pending_activation = engine["pending_activation"]
    if pending_activation is not None:
        source = frozen_v4._require_ref_zone(pending_activation["source"], "pending_activation.source", ("Battlefield", "Hand"))
        frozen_v4._require_ref_controller(source, pending_activation["controller"], "pending_activation.source")
        if source["zone"] == "Hand" and (source["owner"] != actor or pending_activation["controller"] != actor):
            raise FeatureSchemaError("pending Hand activation source must be visible in the actor's own hand")

    pending_discard = engine["pending_discard"]
    if pending_discard is not None:
        resume_stage = pending_discard["resume_stage"]
        resume_source = pending_discard["resume_source"]
        if resume_stage in ("none", "finish_cast", "finish_activation") and resume_source is not None:
            raise FeatureSchemaError("pending_discard resume_source must be absent for this resume_stage")
        if resume_stage in ("finish_spell_resolution", "finish_optional_cost") and resume_source is None:
            raise FeatureSchemaError("pending_discard resume_source is required for this resume_stage")
        if resume_source is not None and resume_source["zone"] != "Stack":
            raise FeatureSchemaError("pending_discard resume_source must still be in Stack until the deferred resume finishes")

    for key in ("pending_optional_cost", "pending_optional_cost_sacrifice"):
        pending = engine[key]
        if pending is None:
            continue
        if admission.return_permanent and key == "pending_optional_cost":
            # (l) An entered permanent's trigger asks (Glint Hawk), so the
            # source is no spell on the stack and no spell waits to finish.
            frozen_v4._require_ref(pending["source"], f"{key}.source")
            if (pending["discard_cards"] or pending["sacrifice_lands"] or pending["discard_payable"]
                    or pending["sacrifice_payable"] or pending["spell_resume_source"] is not None
                    or pending["spell_resume_zone"] is not None):
                raise FeatureSchemaError("a cost to return a permanent stands alone and holds back no spell")
            continue
        source = frozen_v4._require_ref_zone(pending["source"], f"{key}.source", ("Stack",))
        frozen_v4._require_ref_controller(source, pending["player"], f"{key}.source")
        source_present = pending["spell_resume_source"] is not None
        zone_present = pending["spell_resume_zone"] is not None
        if source_present != zone_present:
            raise FeatureSchemaError(f"{key} spell_resume_source and spell_resume_zone must be both present or both absent")
        if pending["spell_resume_source"] is not None:
            spell_resume_source = frozen_v4._require_ref_zone(pending["spell_resume_source"], f"{key}.spell_resume_source", ("Stack",))
            frozen_v4._require_ref_controller(spell_resume_source, pending["player"], f"{key}.spell_resume_source")
    optional = engine["pending_optional_cost"]
    if admission.return_permanent:
        if optional is None:
            raise FeatureSchemaError("a cost to return a permanent requires its pending_optional_cost")
    elif optional is not None and not (optional["discard_payable"] or optional["sacrifice_payable"]):
        raise FeatureSchemaError("pending_optional_cost must have at least one payable branch")
    optional_sacrifice = engine["pending_optional_cost_sacrifice"]
    if optional_sacrifice is not None and len(optional_sacrifice["chosen"]) >= optional_sacrifice["remaining"]:
        raise FeatureSchemaError("pending_optional_cost_sacrifice must still need a land choice")

    pending_spell_copy = engine["pending_spell_copy"]
    if pending_spell_copy is not None:
        parent = frozen_v4._require_ref_zone(pending_spell_copy["parent"], "pending_spell_copy.parent", ("Stack",))
        stage = pending_spell_copy["stage"]
        copy = pending_spell_copy["copy"]
        if stage == "payment":
            if copy is not None:
                raise FeatureSchemaError("pending_spell_copy payment stage cannot already carry a copy")
        else:
            copy = frozen_v4._require_ref_zone(copy, "pending_spell_copy.copy", ("Stack",))
            frozen_v4._require_ref_controller(copy, pending_spell_copy["player"], "pending_spell_copy.copy")
            if copy["arena_id"] == parent["arena_id"]:
                raise FeatureSchemaError("pending_spell_copy copy must be distinct from its parent")

    pending_effect = engine["pending_effect"]
    if pending_effect is not None:
        source = frozen_v4._require_ref(pending_effect["source"], "pending_effect.source")
        frozen_v4._require_ref_controller(source, pending_effect["controller"], "pending_effect.source")
        if frozen_v4._historical_pending_source_v7(extensions) is None:
            raise FeatureSchemaError("pending_effect.source requires its exact V7 historical context")
        choice = pending_effect["choice"]
        if admission.marker is not None:
            # (a) The interposed menu belongs to its own live source; the
            # suspended effect stays visible as it is (B23, B26).
            if choice is None:
                return
        else:
            if choice is None:
                raise FeatureSchemaError("an observed pending_effect must be waiting for a choice")
            frozen_v4._require_actor(actor, choice["player"], "pending_effect")
        choice_kind = choice["choice_kind"]
        if choice_kind == "options":
            if choice["option_count"] < 2:
                raise FeatureSchemaError("pending effect option choice must expose at least two options")
        elif choice_kind == "targets":
            selected_count = len(choice["selected_targets"])
            if choice["min_targets"] > choice["max_targets"]:
                raise FeatureSchemaError("pending effect target choice min_targets exceeds max_targets")
            if selected_count > choice["max_targets"]:
                raise FeatureSchemaError("pending effect target choice selected_targets exceeds max_targets")
            if choice["can_finish"] != (selected_count >= choice["min_targets"]):
                raise FeatureSchemaError("pending effect target choice can_finish disagrees with its minimum")
            selected_keys = [frozen_v4._sort_key(target) for target in choice["selected_targets"]]
            legal_keys = [frozen_v4._sort_key(target) for target in choice["legal_targets"]]
            if len(selected_keys) != len(set(selected_keys)) or len(legal_keys) != len(set(legal_keys)):
                raise FeatureSchemaError("pending effect target choices must not repeat targets")
            if set(selected_keys).intersection(legal_keys):
                raise FeatureSchemaError("pending effect selected_targets and legal_targets must be disjoint")
            if selected_count + len(legal_keys) < choice["min_targets"]:
                raise FeatureSchemaError("pending effect target choice cannot still reach min_targets")
            if selected_count >= choice["max_targets"] and legal_keys:
                raise FeatureSchemaError("pending effect target choice cannot expose legal targets at max_targets")
        elif choice_kind == "color":
            if not choice["legal_colors"] or len(choice["legal_colors"]) != len(set(choice["legal_colors"])):
                raise FeatureSchemaError("pending effect color choice must expose unique legal colors")
        elif choice_kind == "number":
            if choice["minimum"] > choice["maximum"]:
                raise FeatureSchemaError("pending effect number choice minimum exceeds maximum")


def _validate_engine_surface_tuple_v12(projection: dict[str, Any], engine: dict[str, Any], surface: dict[str, Any], actor: str,
                                      admission: _AdmissionV12) -> None:
    """V7's ``_validate_engine_surface_tuple`` with the B26 exceptions (a) and (b), ruling B-F and (l)."""
    engine_stage = engine["current_stage"]
    surface_stage = surface["current_stage"]
    if surface_stage == "priority":
        if engine_stage in ("priority", "halted"):
            return
        if engine_stage in ("pending_cast", "pending_activation") and engine["pending_discard"] is None:
            pending_key = engine_stage
            frozen_v4._require_actor(actor, engine[pending_key]["controller"], engine_stage)
            return
        if engine_stage == "pending_spell_copy":
            frozen_v4._require_actor(actor, engine["pending_spell_copy"]["player"], engine_stage)
            return
        if engine_stage == "pending_effect":
            if admission.marker is not None:
                # (a) The actor is the issuer's player (checked by B25).
                return
            choice = engine["pending_effect"]["choice"]
            if choice is None:
                raise FeatureSchemaError("pending_effect priority tuple requires an active choice")
            frozen_v4._require_actor(actor, choice["player"], engine_stage)
            return
        if engine_stage == "pending_optional_cost_sacrifice":
            frozen_v4._require_actor(actor, engine["pending_optional_cost_sacrifice"]["player"], engine_stage)
            return
        if engine_stage == "pending_optional_cost" and admission.return_permanent:
            # (l) Rust asks this cost in one step, without the use and which
            # surface stages.
            frozen_v4._require_actor(actor, engine["pending_optional_cost"]["player"], engine_stage)
            return
        if engine_stage == "pending_triggers":
            if admission.legend is not None:
                # (b) B13: the legend choice belongs to the current group's
                # controller, whatever triggers wait.
                frozen_v4._require_actor(actor, admission.legend[admission.legend_current]["controller"],
                                         "pending legend rule")
                return
            pending_triggers = engine["pending_triggers"]
            if admission.trigger_targets:
                # Ruling B-F: the first pending trigger's own target menu.
                frozen_v4._require_actor(actor, pending_triggers[0]["controller"], engine_stage)
                return
            if len(pending_triggers) < 2 or pending_triggers[1]["controller"] != pending_triggers[0]["controller"]:
                raise FeatureSchemaError("pending_triggers priority tuple requires a same-controller first trigger group")
            frozen_v4._require_actor(actor, pending_triggers[0]["controller"], engine_stage)
            return
        raise FeatureSchemaError("engine/surface tuple is impossible for Rust priority projection")

    if surface_stage == "declare_blockers_for_attacker":
        if engine_stage != "priority":
            raise FeatureSchemaError("blockers surface reshape must sit over engine priority")
        private_blockers = surface["private_blockers"]
        current_attacker = private_blockers["current_attacker"]
        if current_attacker is None:
            raise FeatureSchemaError("blockers surface reshape requires a current attacker")
        if current_attacker["controller"] != projection["active_player"]:
            raise FeatureSchemaError("blockers current attacker must match active player")
        frozen_v4._require_actor(actor, "p1" if current_attacker["controller"] == "p0" else "p0", surface_stage)
        return

    if surface_stage == "discard_pick":
        discard = engine["pending_discard"]
        if discard is None:
            raise FeatureSchemaError("discard surface reshape requires engine pending_discard")
        if actor != discard["player"]:
            raise FeatureSchemaError("discard surface actor must be the pending discard player")
        if engine_stage == "pending_cast":
            pending_cast = engine["pending_cast"]
            if pending_cast is None or discard["resume_stage"] != "finish_cast" or discard["player"] != pending_cast["controller"]:
                raise FeatureSchemaError("paused cast discard tuple does not match Rust FinishCast shape")
            return
        if engine_stage == "pending_activation":
            pending_activation = engine["pending_activation"]
            if pending_activation is None or discard["resume_stage"] != "finish_activation" or discard["player"] != pending_activation["controller"]:
                raise FeatureSchemaError("paused activation discard tuple does not match Rust FinishActivation shape")
            return
        if engine_stage == "pending_discard":
            if discard["resume_stage"] in ("finish_cast", "finish_activation"):
                raise FeatureSchemaError("FinishCast/FinishActivation discard must coexist with its paused engine context")
            return
        raise FeatureSchemaError("discard surface reshape cannot coexist with this engine stage")

    if surface_stage in ("optional_cost_use", "optional_cost_which"):
        optional = engine["pending_optional_cost"]
        private_optional = surface["private_optional_cost"]
        if engine_stage != "pending_optional_cost" or optional is None:
            raise FeatureSchemaError("optional-cost surface reshape requires engine pending_optional_cost")
        if actor != optional["player"]:
            raise FeatureSchemaError("optional-cost surface actor must be the pending optional-cost player")
        if private_optional["discard_payable"] != optional["discard_payable"] or private_optional["sacrifice_payable"] != optional["sacrifice_payable"]:
            raise FeatureSchemaError("surface optional-cost payable flags must match engine pending_optional_cost")
        if surface_stage == "optional_cost_which" and not (optional["discard_payable"] and optional["sacrifice_payable"]):
            raise FeatureSchemaError("optional_cost_which is only emitted when both costs are payable")
        return

    raise FeatureSchemaError(f"unknown surface stage {surface_stage!r}")


def _same_inherited_target(targets: list[Any], inherited: Any, admission: _AdmissionV12) -> bool:
    """V7's equality, or (g): after B43 gave the inherited target its live
    controller, equal apart from the controller."""
    if targets == [inherited]:
        return True
    if not admission.inherited_rewrite or len(targets) != 1 or targets[0]["target_kind"] != "object":
        return False
    stack_ref, inherited_ref = targets[0]["object"], inherited["object"]
    return ({key: value for key, value in stack_ref.items() if key != "controller"}
            == {key: value for key, value in inherited_ref.items() if key != "controller"})


def _validate_observation_semantics_v12(observation: dict[str, Any], admission: _AdmissionV12) -> None:
    """V7's ``_validate_observation_semantics``, calling the V12 copies."""
    p = observation["projection"]
    turn = p["turn"]
    actor_index = 0 if observation["acting_player"] == "p0" else 1
    public_cards = [
        card
        for zone in p["battlefield"] + p["graveyards"] + [p["exile"]]
        for card in zone
    ]
    observed_node_keys = {
        frozen_v4._stable_key(card["stable"])
        for card in public_cards
    }
    observed_node_keys.update(frozen_v4._stable_key(card["stable"]) for card in observation["own_hand"])
    observed_node_keys.update(
        frozen_v4._stable_key(entry["card"]["stable"])
        for owner_entries in observation["known_library_cards"]
        for entry in owner_entries
    )
    observed_node_keys.update(
        frozen_v4._stable_key(card["stable"])
        for owner_entries in observation["known_hand_cards"]
        for card in owner_entries
    )
    historical_stack_target_refs = [
        target["object"]
        for item in p["stack"]
        for target in item["targets"]
        if target["target_kind"] == "object"
    ]
    historical_stack_target_ids = {id(ref) for ref in historical_stack_target_refs}
    historical_source_refs_v7 = []
    for record in observation["extensions"]["historical_public_sources"]:
        historical_source_refs_v7.append(record["source"])
        context = record["context"]
        if context["kind"] == "stack":
            historical_source_refs_v7.append(p["stack"][context["stack_index"]]["source"])
        elif context["kind"] == "pending_effect":
            historical_source_refs_v7.append(p["engine_context"]["pending_effect"]["source"])
        else:
            # pending_trigger: the live source is intentionally hidden
            # (unrevealed in the owner's library), so
            # engine_context.pending_triggers[position]["source"] is None
            # for exactly that reason -- there is no live counterpart ref to
            # add here beyond record["source"], already appended above.
            if context["kind"] != "pending_trigger":
                raise FeatureSchemaError(f"unknown historical source context kind: {context['kind']}")
    pending_copy = p["engine_context"]["pending_spell_copy"]
    if (pending_copy is not None and pending_copy["inherited_target"]["target_kind"] == "object"
            and any(record["source"] == pending_copy["inherited_target"]["object"]
                    for record in observation["extensions"]["historical_public_sources"])):
        # (h) An unmodified inherited target equal to a historical record's
        # source is that record's view of the incarnation (B44).
        historical_source_refs_v7.append(pending_copy["inherited_target"]["object"])
    historical_source_ids_v7 = {id(ref) for ref in historical_source_refs_v7}
    identity_by_key: dict[tuple[int, int], tuple[int, str, str, str]] = {}
    for ref in frozen_v4._iter_card_refs_by_schema(observation, frozen_v4.OBSERVATION_SPEC):
        if id(ref) in historical_stack_target_ids or id(ref) in historical_source_ids_v7:
            continue
        key = frozen_v4._stable_key(ref)
        identity = frozen_v4._stable_identity(ref)
        previous = identity_by_key.get(key)
        if previous is not None and previous != identity:
            raise FeatureSchemaError("inconsistent repeated stable reference for same incarnation")
        identity_by_key[key] = identity
    for ref in historical_stack_target_refs:
        key = frozen_v4._stable_key(ref)
        previous = identity_by_key.get(key)
        if previous is not None and (
            previous[0],
            previous[1],
            previous[3],
        ) != frozen_v4._historical_stack_target_identity(ref):
            raise FeatureSchemaError(
                "inconsistent historical stack target reference for same incarnation"
            )
        if previous is None:
            identity_by_key[key] = frozen_v4._stable_identity(ref)
    for ref in historical_source_refs_v7:
        key = frozen_v4._stable_key(ref)
        previous = identity_by_key.get(key)
        if previous is not None and (previous[0], previous[1], previous[3]) != frozen_v4._historical_stack_target_identity(ref):
            raise FeatureSchemaError("historical source changes immutable facts of the same incarnation")
        if previous is None:
            identity_by_key[key] = frozen_v4._stable_identity(ref)
    for card in public_cards:
        characteristics = card["characteristics"]
        keywords = characteristics["effective_keywords"]
        if characteristics["effective_color_mask"] >= (1 << len(frozen_v4.MANA_COLORS)):
            raise FeatureSchemaError("effective_color_mask uses bits outside the stable WUBRGC mask")
        if keywords["landwalk_mask"] >= (1 << len(frozen_v4.MANA_COLORS)):
            raise FeatureSchemaError("landwalk_mask uses bits outside the stable WUBRGC mask")
        subtype_ids = characteristics["effective_subtype_ids"]
        if subtype_ids != sorted(set(subtype_ids)):
            raise FeatureSchemaError("effective_subtype_ids must be sorted and unique")
        uses = card["ability_uses_this_turn"]
        use_keys = [(entry["ability_kind"], entry["ability_index"]) for entry in uses]
        kind_order = {"mana": 0, "activated": 1}
        sorted_keys = sorted(set(use_keys), key=lambda key: (kind_order[key[0]], key[1]))
        if use_keys != sorted_keys or any(entry["uses"] == 0 for entry in uses):
            raise FeatureSchemaError("ability_uses_this_turn must have sorted unique kind/index keys and positive uses")
        goads = card["goaded_by"]
        goad_players = [entry["player"] for entry in goads]
        if goad_players != sorted(set(goad_players), key=frozen_v4.SEATS.index):
            raise FeatureSchemaError("goaded_by must be sorted and unique by player")
        if any(entry["expires_at_turn"] < turn for entry in goads):
            raise FeatureSchemaError("goaded_by expiry cannot precede projection.turn")
        for field in ("plotted_turn", "entered_battlefield_turn"):
            value = card[field]
            if value is not None and value > turn:
                raise FeatureSchemaError(f"{field} cannot be in the future relative to projection.turn")
    for status in p["player_status"]:
        dungeon = status["dungeon"]
        if (dungeon["dungeon_id"] is None) != (dungeon["room_id"] is None):
            raise FeatureSchemaError("dungeon_id and room_id must be present or absent together")
        completed = dungeon["completed_dungeons"]
        if completed != sorted(set(completed)):
            raise FeatureSchemaError("completed_dungeons must be sorted and unique")
    stack_by_key: dict[tuple[int, int], tuple[int, dict[str, Any]]] = {}
    for i, item in enumerate(p["stack"]):
        if item["stack_index"] != i:
            raise FeatureSchemaError("stack_index must match recorded stack position")
        if item["is_copy"] and item["stack_item_kind"] != "spell":
            raise FeatureSchemaError("only spell stack items may be marked as copies")
        key = frozen_v4._stable_key(item["source"])
        if key in stack_by_key:
            prior_item = stack_by_key[key][1]
            if (
                prior_item["stack_item_kind"] == "spell"
                or item["stack_item_kind"] == "spell"
            ):
                raise FeatureSchemaError(
                    "spell stack items must have distinct stable object incarnations"
                )
            # Multiple activated/triggered abilities from the same source
            # may coexist legally (for example sacrificing Experimental
            # Synthesizer places its activated ability and leaves trigger on
            # the stack). Their ordered item semantics remain in the
            # canonical observation digest; object-graph references share
            # the one physical source node. Keep the topmost entry for
            # pending-effect source validation below.
        stack_by_key[key] = (i, item)
        observed_node_keys.add(key)
        if item["stack_item_kind"] == "spell":
            if item["cast_method"] is None:
                raise FeatureSchemaError("spell stack items must expose cast_method")
        elif item["cast_method"] is not None:
            raise FeatureSchemaError("non-spell stack items cannot expose cast_method")
        paid_keys = [frozen_v4._stable_key(ref) for ref in item["paid_cost_refs"]]
        if len(paid_keys) != len(set(paid_keys)):
            raise FeatureSchemaError("paid_cost_refs must not repeat an object incarnation")
        for target in item["targets"]:
            if (
                target["target_kind"] == "object"
                and target["object"]["zone"] not in {"Battlefield", "Stack", "Graveyard"}
            ):
                raise FeatureSchemaError(
                    "historical object stack targets must have Battlefield, Stack, or Graveyard provenance"
                )
    combat = p["combat"]
    attacker_keys = [frozen_v4._stable_key(ref) for ref in combat["ordered_attackers"]]
    if len(attacker_keys) != len(set(attacker_keys)):
        raise FeatureSchemaError("ordered_attackers must not repeat an object incarnation")
    if any(key not in observed_node_keys for key in attacker_keys):
        raise FeatureSchemaError("ordered_attackers must resolve to observed object nodes")
    blocked_attacker_keys: list[tuple[int, int]] = []
    for attacker, blockers in combat["attacker_to_ordered_blockers"]:
        attacker_key = frozen_v4._stable_key(attacker)
        blocked_attacker_keys.append(attacker_key)
        blocker_keys = [frozen_v4._stable_key(blocker) for blocker in blockers]
        if attacker_key not in set(attacker_keys):
            raise FeatureSchemaError(
                "blocked attacker must appear in ordered_attackers"
            )
        if len(blocker_keys) != len(set(blocker_keys)):
            raise FeatureSchemaError(
                "ordered blockers must not repeat an object incarnation"
            )
        if any(key not in observed_node_keys for key in blocker_keys):
            raise FeatureSchemaError(
                "ordered blockers must resolve to observed object nodes"
            )
    if len(blocked_attacker_keys) != len(set(blocked_attacker_keys)):
        raise FeatureSchemaError(
            "attacker_to_ordered_blockers must not repeat an attacker"
        )
    _validate_engine_context_v12(p["engine_context"], observation["acting_player"], p["stack"], observation["extensions"],
                                 admission)
    for owner_index, entries in enumerate(observation["known_library_cards"]):
        owner = "p0" if owner_index == 0 else "p1"
        positions: list[int] = []
        identities: set[tuple[int, int]] = set()
        for entry in entries:
            position = entry["position"]
            ref = entry["card"]["stable"]
            if ref["zone"] != "Library" or ref["owner"] != owner:
                raise FeatureSchemaError("known library card must belong to the indexed owner and remain in Library")
            if position >= p["library_counts"][owner_index]:
                raise FeatureSchemaError("known library position is outside the visible library count")
            if frozen_v4._stable_key(ref) in identities:
                raise FeatureSchemaError("known library knowledge repeats one object incarnation")
            identities.add(frozen_v4._stable_key(ref))
            positions.append(position)
        if positions != sorted(set(positions)):
            raise FeatureSchemaError("known library positions must be unique and strictly sorted")
    if observation["known_hand_cards"][actor_index]:
        raise FeatureSchemaError("known_hand_cards must not duplicate the acting player's own_hand")
    for owner_index, entries in enumerate(observation["known_hand_cards"]):
        owner = "p0" if owner_index == 0 else "p1"
        identities: set[tuple[int, int]] = set()
        for card in entries:
            ref = card["stable"]
            if ref["zone"] != "Hand" or ref["owner"] != owner:
                raise FeatureSchemaError("known hand card must belong to the indexed owner and remain in Hand")
            key = frozen_v4._stable_key(ref)
            if key in identities:
                raise FeatureSchemaError("known hand knowledge repeats one object incarnation")
            identities.add(key)
        if len(entries) > p["hand_counts"][owner_index]:
            raise FeatureSchemaError("known hand identities exceed the visible hand count")
    relation_keys: set[str] = set()
    for relation in p["object_relations"]:
        kind = relation["relation_kind"]
        object_key = frozen_v4._stable_key(relation["object"])
        related_key = frozen_v4._stable_key(relation["attached_to"] if kind == "attached_to" else relation["exiled_by"])
        if object_key not in observed_node_keys or related_key not in observed_node_keys:
            raise FeatureSchemaError("object relation endpoints must resolve to observed object nodes")
        relation_key = frozen_v4._sort_key(relation)
        if relation_key in relation_keys:
            raise FeatureSchemaError("object_relations must not repeat a relation")
        relation_keys.add(relation_key)
    for effect in p["continuous_effects"]:
        for field in ("add_color_mask", "remove_color_mask", "add_landwalk_mask", "remove_landwalk_mask", "prevent_damage_from_color_mask"):
            if effect[field] >= (1 << len(frozen_v4.MANA_COLORS)):
                raise FeatureSchemaError(f"{field} uses bits outside the stable WUBRGC mask")
        for field in ("add_subtype_ids", "remove_subtype_ids"):
            values = effect[field]
            if values != sorted(set(values)):
                raise FeatureSchemaError(f"{field} must be sorted and unique")
        if effect["source"] is not None and frozen_v4._stable_key(effect["source"]) not in observed_node_keys:
            raise FeatureSchemaError("continuous effect source must resolve to an observed object node")
        if any(frozen_v4._stable_key(ref) not in observed_node_keys for ref in effect["affected_objects"]):
            raise FeatureSchemaError("continuous effect affected_objects must resolve to observed object nodes")
        affected_players = effect["affected_players"]
        if affected_players != sorted(set(affected_players), key=frozen_v4.SEATS.index):
            raise FeatureSchemaError("continuous effect affected_players must be sorted and unique")
        if not effect["global"] and not effect["affected_objects"] and not affected_players:
            raise FeatureSchemaError("continuous effect must declare an object, player, or global scope")
    pending_spell_copy = p["engine_context"]["pending_spell_copy"]
    if pending_spell_copy is not None:
        parent = frozen_v4._require_ref(pending_spell_copy["parent"], "pending_spell_copy.parent")
        parent_entry = stack_by_key.get(frozen_v4._stable_key(parent))
        if parent_entry is None or parent_entry[1]["stack_item_kind"] != "spell":
            raise FeatureSchemaError("pending_spell_copy parent must resolve to a live spell on the stack")
        parent_index, parent_item = parent_entry
        if not _same_inherited_target(parent_item["targets"], pending_spell_copy["inherited_target"], admission):
            raise FeatureSchemaError("pending_spell_copy inherited_target must match its parent spell target")
        if pending_spell_copy["stage"] == "payment":
            if parent_index != len(p["stack"]) - 1:
                raise FeatureSchemaError("pending_spell_copy payment parent must be the top stack item")
        else:
            copy = frozen_v4._require_ref(pending_spell_copy["copy"], "pending_spell_copy.copy")
            copy_entry = stack_by_key.get(frozen_v4._stable_key(copy))
            if copy_entry is None:
                raise FeatureSchemaError("pending_spell_copy copy must resolve to a live stack item")
            copy_index, copy_item = copy_entry
            if not copy_item["is_copy"] or copy_item["stack_item_kind"] != "spell":
                raise FeatureSchemaError("pending_spell_copy copy must resolve to a copied spell")
            if copy_item["controller"] != pending_spell_copy["player"]:
                raise FeatureSchemaError("pending_spell_copy stack-item controller must match the copying player")
            if not _same_inherited_target(copy_item["targets"], pending_spell_copy["inherited_target"], admission):
                raise FeatureSchemaError("pending_spell_copy inherited_target must match the copied spell target")
            if copy_index != len(p["stack"]) - 1 or copy_index != parent_index + 1:
                raise FeatureSchemaError("pending_spell_copy copy must be directly above its parent on the stack")
    frozen_v4._validate_surface_context(p["surface_context"], p, observation["acting_player"])
    _validate_engine_surface_tuple_v12(p, p["engine_context"], p["surface_context"], observation["acting_player"],
                                       admission)
    for permission in p["exile_play_permissions"]:
        if permission["zone_change_generation"] != permission["object"]["zone_change_count"]:
            raise FeatureSchemaError("permission zone_change_generation does not match object incarnation")
