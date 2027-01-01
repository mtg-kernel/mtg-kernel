"""Design v8 B26: V12's validator copy agrees with V7's validator.

V12 owns a copy of features_v7.py's ``_validate_extensions_v7``,
``_validate_engine_context``, ``_validate_engine_surface_tuple`` and
``_validate_observation_semantics`` that differs only by the enumerated
exceptions (a)-(f), ruling B-F, the C/R addendum v3's (g)-(j) (B44), each
active only on the decisions that name it, (k), a pending effect beside
waiting pending triggers (mtg-kernel/mtg-kernel#1111), and (l), the optional
cost to return a permanent (issue 1606), active only on its own menu. On
every observation without one of them, both must accept, or both must refuse
with the same error text: the existing parity cases (when their exports are set, the C/R
addendum's fixtures among the coverage cases), the synthetic fixtures, and a
mutation corpus of each.
"""
from __future__ import annotations

import copy
import json
from pathlib import Path
import unittest

from mtg_kernel_rl import features_v7 as v7
from mtg_kernel_rl import features_v12 as v12
from test_features_v10 import in_game
from test_features_v12 import with_extension


def frozen_outcome(base: dict) -> str:
    try:
        v7.assert_observation_classified(base)
    except v7.FeatureSchemaError as error:
        return f"refuses: {error}"
    except Exception as error:  # noqa: BLE001: compared as text
        return f"raises {type(error).__name__}: {error}"
    return "accepts"


def copy_outcome(base: dict) -> str:
    admission = v12._AdmissionV12()
    try:
        v7.OBSERVATION_SPEC.validate(base, ("observation",))
        v12._validate_extensions_v12(base, admission)
        v12._validate_observation_semantics_v12(base, admission)
    except v7.FeatureSchemaError as error:
        return f"refuses: {error}"
    except Exception as error:  # noqa: BLE001: compared as text
        return f"raises {type(error).__name__}: {error}"
    return "accepts"


def relaxed_base(observation: dict) -> dict | None:
    """The V4 observation V12 validates, or None for a pregame decision.
    V12 consumes a face-down grant before it validates (exception (i), B42),
    so the grant is left out here too."""
    raw, _ = v12.split_extension(observation)
    raw = {key: value for key, value in raw.items() if key != "known_face_down_cards"}
    relaxed = v12.sanitize_observation(raw)
    base, london = v12.predecessor.predecessor._split_observation(relaxed)
    return None if london is not None else base


def exception_free(base: dict) -> bool:
    """No enumerated exception can apply: no pending effect beside waiting
    pending triggers (k), no PendingTrigger record (f), no
    Hand- or Library-zone triggered or nonspell record (d, e), no
    card-selection library (c), and no unmodified inherited copy target equal
    to a historical record's source (h). (a), (b), B-F, (g), (j) and (l) need
    a marker, a legend rule, a trigger target menu, B43's rewrite, a
    copy-entry marker or the menu that returns a permanent, none of which the
    default admission has; (i) is left out of the base (``relaxed_base``).
    """
    copied = base["projection"]["engine_context"]["pending_spell_copy"]
    if (copied is not None and copied["inherited_target"]["target_kind"] == "object"
            and any(record["source"] == copied["inherited_target"]["object"]
                    for record in base["extensions"]["historical_public_sources"])):
        return False
    for record in base["extensions"]["historical_public_sources"]:
        if record["context"]["kind"] == "pending_trigger":
            return False
        if record["source"]["zone"] in ("Hand", "Library") and record["stack_item_kind"] != "activated_ability":
            return False
    pending = base["projection"]["engine_context"]["pending_effect"]
    if pending is not None and base["projection"]["engine_context"]["pending_triggers"]:
        return False
    choice = None if pending is None else pending["choice"]
    return not (choice is not None and choice.get("purpose") == "card_selection")


def mutations(base: dict):
    """A deterministic corpus of single-field mutations of one observation."""
    yield "identity", base
    p = base["projection"]
    engine = p["engine_context"]
    for stage in ("priority", "pending_effect", "pending_triggers", "halted", "pending_cast"):
        mutated = copy.deepcopy(base)
        mutated["projection"]["engine_context"]["current_stage"] = stage
        yield f"engine stage {stage}", mutated
    mutated = copy.deepcopy(base)
    mutated["acting_player"] = "p1" if base["acting_player"] == "p0" else "p0"
    yield "actor", mutated
    if p["stack"]:
        mutated = copy.deepcopy(base)
        mutated["projection"]["stack"][0]["stack_index"] = 7
        yield "stack index", mutated
        mutated = copy.deepcopy(base)
        mutated["projection"]["stack"][-1]["controller"] = (
            "p1" if p["stack"][-1]["controller"] == "p0" else "p0")
        yield "stack controller", mutated
    records = base["extensions"]["historical_public_sources"]
    if records:
        mutated = copy.deepcopy(base)
        mutated["extensions"]["historical_public_sources"].reverse()
        yield "history order", mutated
        mutated = copy.deepcopy(base)
        mutated["extensions"]["historical_public_sources"][0]["source"]["controller"] = (
            "p1" if records[0]["source"]["controller"] == "p0" else "p0")
        yield "history controller", mutated
        mutated = copy.deepcopy(base)
        mutated["extensions"]["historical_public_sources"].pop()
        yield "history dropped", mutated
    if engine["pending_effect"] is not None:
        mutated = copy.deepcopy(base)
        mutated["projection"]["engine_context"]["pending_effect"]["choice"] = None
        yield "pending choice dropped", mutated
        choice = engine["pending_effect"]["choice"]
        if choice is not None:
            mutated = copy.deepcopy(base)
            mutated["projection"]["engine_context"]["pending_effect"]["choice"]["player"] = (
                "p1" if choice["player"] == "p0" else "p0")
            yield "pending choice player", mutated
    if engine["pending_triggers"]:
        mutated = copy.deepcopy(base)
        mutated["projection"]["engine_context"]["pending_triggers"] = engine["pending_triggers"][:1]
        yield "one pending trigger", mutated
    for seat in (0, 1):
        if p["battlefield"][seat]:
            mutated = copy.deepcopy(base)
            mutated["projection"]["battlefield"][seat][0]["goaded_by"] = [
                {"player": "p0", "expires_at_turn": 0}]
            yield f"goad seat {seat}", mutated
    mutated = copy.deepcopy(base)
    mutated["known_hand_cards"][0 if base["acting_player"] == "p0" else 1] = [
        card for card in base["own_hand"][:1]]
    yield "own known hand", mutated


class ValidatorCopyAgreementTests(unittest.TestCase):
    def cases(self) -> list[tuple[str, dict]]:
        from flat_v9_exports import optional_export

        out = [("synthetic in-game", with_extension(in_game()))]
        for variable in ("MTG_KERNEL_FLAT_V9_PARITY_OUT", "MTG_KERNEL_FLAT_V9_CUBE_PARITY_OUT",
                         "MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT"):
            path = optional_export(variable)
            if path is None:
                continue
            data = json.loads(Path(path).read_text())
            groups = data if isinstance(data, list) else data.get("cases", data.get("encoded", []))
            if isinstance(data, dict) and "refused" in data:
                groups = data["encoded"] + data["refused"]
            for index, case in enumerate(groups):
                if case.get("observation") is not None:
                    out.append((case.get("label", f"{variable} case {index}"), case["observation"]))
        return out

    def test_the_copy_agrees_with_v7_on_every_case_and_mutation(self):
        for label, observation in self.cases():
            with self.subTest(case=label):
                base = relaxed_base(observation)
                if base is None:
                    continue
                for name, mutated in mutations(base):
                    if exception_free(mutated):
                        with self.subTest(mutation=name):
                            self.assertEqual(copy_outcome(mutated), frozen_outcome(mutated))

    def test_the_copy_admits_a_pending_effect_beside_waiting_triggers(self):
        """Exception (k) (mtg-kernel/mtg-kernel#1111): where V7 refuses a
        pending effect beside waiting pending triggers, the copy accepts it,
        and with the triggers gone both accept."""
        observation = with_extension(in_game())
        actor = observation["acting_player"]
        source = copy.deepcopy(observation["projection"]["battlefield"][0][0]["stable"])
        engine = observation["projection"]["engine_context"]
        engine["current_stage"] = "pending_effect"
        engine["pending_effect"] = {"source": source, "controller": actor,
                                    "choice": {"choice_kind": "options", "player": actor,
                                               "structural_path": [0], "option_count": 2}}
        observation["extensions"]["historical_public_sources"] = [
            {"context": {"kind": "pending_effect"}, "source": source, "stack_item_kind": "triggered_ability"}]
        base = relaxed_base(observation)
        self.assertEqual((copy_outcome(base), frozen_outcome(base)), ("accepts", "accepts"))
        base["projection"]["engine_context"]["pending_triggers"] = [
            {"source": source, "controller": actor, "kicked": False, "trigger_kind": "triggered_ability"}]
        self.assertFalse(exception_free(base))
        self.assertEqual((copy_outcome(base), frozen_outcome(base)),
                         ("accepts", "refuses: engine pending contexts do not match a permitted Rust "
                                     "coexistence shape"))


if __name__ == "__main__":
    unittest.main()
