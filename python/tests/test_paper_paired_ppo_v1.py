"""Synthetic cases for the preregistration draft. No games or device code."""

from functools import lru_cache
from hashlib import sha256
import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import environment_randomization_v2_reference as environment
import nine_deck_baseline_v1 as baseline
import paper_paired_ppo_v1 as study


def digest(*parts):
    return sha256(study.canonical(parts).encode()).hexdigest()


def projected_opening(cards, seed, owner):
    initial = environment.derive_seed(seed, owner, "initial-library-shuffle", 0)
    ordered = environment.permutation_for(initial, cards)
    return [ordered[:7], ordered[7:]]


@lru_cache(maxsize=2)
def opening_hashes(*, catalog_order=False):
    path = study.ROOT / "data/runtime_decks_v1.json"
    if catalog_order:
        mains = {d["id"]: [c["card_id"] for c in d["materialized_mainboard"]]
                 for d in json.loads(path.read_bytes())["decks"]}
    else:
        mains = {name: d["mainboard"] for name, d in
                 zip(baseline.DECK_NAMES, baseline.load_decks(path), strict=True)}
    hashes = {}
    for a, b, seed, seat, _ in study.panel(baseline.DECK_NAMES):
        p0, p1 = (a, b) if seat == "p0" else (b, a)
        hashes[a, b, seed, seat] = digest(projected_opening(mains[p0], seed, "p0"),
                                         projected_opening(mains[p1], seed, "p1"))
    return hashes


def published(seed, arm):
    def optimizer(i):
        item = dict(decisions=65, adam_step=4*i, shuffle_seeds=study.shuffle_seeds(seed, i),
                    orders_sha256=digest("orders", seed, i))
        if arm == "entities":
            item.update(dropout_seed=study.dropout_seed(seed),
                        rng_before_sha256=digest("stream", seed, i-1),
                        rng_after_sha256=digest("stream", seed, i))
        return item

    return [dict(block=i, games=1620*i, elapsed_ms=i*60_000*(6 if arm == "net8" else 9),
                 checkpoint=digest("ckpt", seed, arm, i), optimizer=optimizer(i)) for i in range(1, 51)]


def fixture(budget="games", opponent="basilisk2"):
    plan = study.schedule()
    identity = dict(panel_sha256=plan["panel_sha256"][opponent], protocol_sha256=digest("protocol"),
                    opponent_checkpoint_sha256=study.REBOUND[opponent],
                    opponent_sha256=digest(opponent), allocation_sha256=digest("allocation"))
    examples = [
        dict(learner_deck=a, opponent_deck=b, deal_seed=d, seat=s, starting_player=first,
             ending="natural", deal_sha256=opening_hashes()[a, b, d, s])
        for a, b, d, s, first in study.panel(plan["decks"])
    ]
    runs = []
    for seed in plan["training_seeds"]:
        for arm in study.ARMS:
            pubs = published(seed, arm)
            block = 50 if budget == "games" else (40 if arm == "net8" else 26)
            games = [dict(g, checkpoint_sha256=pubs[block-1]["checkpoint"],
                          opponent_sha256=identity["opponent_sha256"],
                          opponent_checkpoint_sha256=identity["opponent_checkpoint_sha256"],
                          outcome=("win" if g["seat"] == "p0" else "draw")
                          if arm == "entities" else "loss") for g in examples]
            initial = digest("initial_parameters", seed, arm)
            attempt = dict(status="complete", elapsed_ms=pubs[-1]["elapsed_ms"],
                           initial_parameters_sha256=initial,
                           receipt_sha256=digest("attempt", seed, arm))
            runs.append(dict(**identity, training_seed=seed, arm=arm, status="complete",
                             initialization_seed=seed, initial_parameters_sha256=initial,
                             regenerated_parameters_sha256=initial,
                             ordinal=plan["serial_order"].index([seed, arm]), attempts=[attempt],
                             training_schedule_sha256=study.training_identity(seed), publications=pubs,
                             evaluated_checkpoint=pubs[block-1]["checkpoint"], games=games))
            if arm == "entities":
                runs[-1]["entity_embedding_seed"] = seed
    return dict(**identity, budget=budget, opponent=opponent, runs=runs,
                preflight_ms=60000, evaluation_ms=32000000, replay_ms=24000000)


class DesignTests(unittest.TestCase):
    def test_registered_deals_follow_the_physical_shuffle_and_both_seats(self):
        fixture_path = study.ROOT / "data/environment_randomization_v2/reset_physical_trajectory_goldens_v1.json"
        for case in json.loads(fixture_path.read_bytes())["reset_cases"]:
            for owner in ("p0", "p1"):
                raw = case["input"]
                actual = projected_opening(raw[owner]["source_card_definition_ids"],
                                           raw["pair_environment_seed"], owner)
                expected = case["expected_projection"][owner]
                self.assertEqual(actual, [expected["opening_hand_card_definition_ids"],
                                          expected["remaining_library_card_definition_ids"]])
        hands = opening_hashes()
        self.assertEqual(len(hands), 1944)
        self.assertEqual(len(set(hands.values())), 1836)
        for (a, b, seed, seat), value in hands.items():
            if seat == "p0":
                self.assertEqual(value == hands[a, b, seed, "p1"], a == b)
        self.assertEqual(sha256(study.canonical(sorted(hands.items())).encode()).hexdigest(),
                         study.DEVELOPMENT_DEALS_SHA)

    def test_consistent_catalog_order_across_both_arms_still_refuses(self):
        wrong = opening_hashes(catalog_order=True)
        self.assertTrue(set(wrong.values()).isdisjoint(opening_hashes().values()))
        data = fixture()
        for run in data["runs"]:
            for game in run["games"]:
                game["deal_sha256"] = wrong[game["learner_deck"], game["opponent_deck"],
                                            game["deal_seed"], game["seat"]]
        with self.assertRaisesRegex(ValueError, "registered opening"):
            study.analyze(data)

    def test_development_schedule_is_frozen_and_disjoint(self):
        plan = study.schedule()
        self.assertEqual(plan["decision"], "design_only")
        self.assertEqual(plan["required_directional_wins"], 8)
        self.assertEqual(plan["label"], "rerun under declared settings")
        for field in ("launch_authorized", "spending_authorized", "holdout_exposure_authorized"):
            self.assertFalse(plan[field])
        self.assertEqual(sha256(study.canonical(plan).encode()).hexdigest(),
                         "faaf6fcb867b312faf10eeb0ee0c364c397e50449abb1bda441c3660e985a418")
        values = plan["training_seeds"] + plan["scaling_seeds"]
        self.assertEqual(len(set(plan["panel_sha256"].values())), 3)
        panel = list(study.panel(plan["decks"]))
        self.assertEqual(len(set(panel)), 1944)
        self.assertEqual(sum(row[4] == "p0" for row in panel), 972)
        self.assertEqual(sum(row[3] == row[4] for row in panel), 972)
        values.extend(row[2] for row in panel if row[3] == "p0")
        self.assertEqual(len(set(values)), 2*study.N + 972)
        self.assertTrue(all(0 <= x < 2**53 for x in values))
        units = study.training_block(plan["training_seeds"][0], 1)
        self.assertEqual(len(set(g[2] for g in units)), 810)
        self.assertEqual(sum(g[3] for g in units), 405)
        for kind, count in (("current", 243), ("previous", 405), ("g115", 162)):
            self.assertEqual(sum(g[4] == kind for g in units), count)

    def test_direction_requires_eight_of_nine_even_with_ties(self):
        s = study.summarize([1]*8 + [-1], 1, True)
        self.assertEqual(s["two_sided_sign_p"], [5, 128])
        self.assertEqual(s["direction"], "support")
        self.assertTrue(s["meets_scaling_score_condition"])
        self.assertEqual(s["resamples"], 387420489)
        for other in ([-1, -1], [0, 0]):
            s = study.summarize([1]*7 + other, 1, True)
            self.assertEqual(s["direction"], "inconclusive")
            self.assertFalse(s["meets_scaling_score_condition"])
        for reversal in (-8, -9):
            s = study.summarize([1]*8 + [reversal], 1944, True)
            self.assertEqual(s["direction"], "support")
            self.assertFalse(s["meets_scaling_score_condition"])

    def test_pair_specific_optimization_seeds_are_frozen_and_disjoint(self):
        table = [[s, [study.shuffle_seeds(s, b) for b in range(1, 51)], study.dropout_seed(s)]
                 for s in study.schedule()["training_seeds"]]
        self.assertEqual(sha256(study.canonical(table).encode()).hexdigest(),
                         "9a3f92178c891c9a51f59e3c512cbe0ad732979f921261957356d0d670104123")
        values = [n for s, rows, stream in table for n in [s, stream] + sum(rows, [])]
        self.assertEqual(len(values), 918)
        self.assertEqual(len(set(n & 0xffffffff for n in values)), len(values))
        for bad in (0, True, 51):
            with self.assertRaises(ValueError):
                study.shuffle_seeds(table[0][0], bad)
        with self.assertRaises(ValueError):
            study.dropout_seed(study.seed("scale", 0))

    def test_optimizer_receipts_check_effective_streams_counts_and_order(self):
        net, entity, _, other = fixture()["runs"][:4]
        first = entity["publications"][0]["optimizer"]
        following = entity["publications"][1]["optimizer"]
        second_pair = other["publications"][0]["optimizer"]
        for record, key, bad, reason in (
                (first, "shuffle_seeds", [0, 1], "shuffle seeds"),
                (first, "dropout_seed", second_pair["dropout_seed"], "dropout seed"),
                (first, "rng_before_sha256", second_pair["rng_before_sha256"], "reused initial"),
                (first, "orders_sha256", digest("unpaired"), "orders differ"),
                (following, "adam_step", 2, "minibatch count"),
                (following, "rng_before_sha256", first["rng_before_sha256"], "interrupted")):
            orders, starts = {}, set()
            study.check_optimizer(net, orders, starts)
            study.check_optimizer(other, orders, starts)
            original = record[key]
            record[key] = bad
            with self.assertRaisesRegex(ValueError, reason):
                study.check_optimizer(entity, orders, starts)
            record[key] = original
        # Different games can produce different widths and orders for the same seed.
        first.update(decisions=66, orders_sha256=digest("66"))
        orders = {}
        study.check_optimizer(net, orders, set())
        study.check_optimizer(entity, orders, set())

    def test_exact_signs_ties_and_resampling_by_seed(self):
        s = study.summarize([2]*study.N, 1, True)
        self.assertEqual(s["two_sided_sign_p"], [1, 2**(study.N-1)])
        self.assertEqual(s["direction"], "support")
        self.assertEqual(s["seed_resample_percentiles_025_975"], [[1, 1], [1, 1]])
        self.assertEqual(s["resamples"], study.N**study.N)
        s = study.summarize([2]*4 + [0]*(study.N-5) + [-2], 1, True)
        self.assertEqual(s["mean_score_delta"], study.ratio(3, study.N))
        self.assertEqual(s["two_sided_sign_p"], [3, 8])
        self.assertEqual(s["direction"], "inconclusive")
        self.assertEqual((s["better"], s["worse"], s["tied"]), (4, 1, study.N-5))
        self.assertEqual(study.summarize([0]*study.N, 1, True)["two_sided_sign_p"], [1, 1])
        self.assertEqual(study.summarize([-1]*study.N, 1, True)["direction"], "reversed")
        # Each two-point difference contributes 1/6. Quantiles of Bin(6, 1/2) are 1 and 5.
        self.assertEqual(study.percentiles([2]*3 + [0]*3), [2, 10])
        self.assertEqual(study.percentiles(list(range(-4, 5)))[0], -study.percentiles(list(range(-4, 5)))[1])
        with self.assertRaises(ValueError):
            study.summarize([0]*5, 1, True)

    def test_primary_report_includes_both_seats_and_replays_after_reordering(self):
        data = fixture()
        report = study.analyze(data)
        self.assertTrue(report["primary"])
        self.assertEqual(report["games_per_arm_per_seed"], 1944)
        self.assertEqual(report["summary"]["mean_score_delta"], [3, 4])
        self.assertEqual(len(report["pairs"]), study.N)
        for row in report["pairs"]:
            self.assertEqual(row["selected"]["net8"]["games"], 81000)
            self.assertEqual(len(row["matchups"]), 81)
            self.assertEqual(row["matchups"][0]["by_seat"]["entities"]["p1"],
                             {"win": 0, "draw": 12, "loss": 0})
            self.assertEqual(row["delta_half_points"], 2916)
            self.assertEqual(row["by_arm"]["entities"], {"mean_score": [3, 4], "win_rate": [1, 2]})
        data["runs"].reverse()
        for run in data["runs"]:
            run["games"].reverse()
        self.assertEqual(report, study.analyze(data))

    def test_time_endpoint_uses_last_recoverable_publication_at_or_before_cap(self):
        data = fixture("time", "g115")
        report = study.analyze(data)
        self.assertFalse(report["primary"])
        self.assertNotIn("two_sided_sign_p", report["summary"])
        self.assertNotIn("meets_scaling_score_condition", report["summary"])
        pair = report["pairs"][0]["selected"]
        self.assertEqual([pair[a]["block"] for a in study.ARMS], [40, 26])
        data["runs"][0]["publications"][39]["elapsed_ms"] += 1
        with self.assertRaisesRegex(ValueError, "evaluated checkpoint"):
            study.analyze(data)

    def test_incomplete_history_invalid_cost_and_wrong_budget_refuse(self):
        rows = published(study.TRAINING_SEEDS[0], "net8")
        for bad in (rows[:-1], rows[::-1], [dict(rows[0], games=True)] + rows[1:],
                    rows[:-1] + [dict(rows[-1], elapsed_ms=study.LIMIT_MS + 1)],
                    [dict(r, elapsed_ms=r["elapsed_ms"] + study.TIME_MS) for r in rows]):
            with self.assertRaises(ValueError):
                study.checkpoint(bad, "time")
        with self.assertRaises(ValueError):
            study.checkpoint(rows, "best")

    def test_run_and_training_bindings(self):
        data = fixture()
        first, second, third = data["runs"][:3]
        for key in study.IDENTITIES:
            data["runs"][0] = dict(first, **{key: digest("unmatched")})
            with self.assertRaisesRegex(ValueError, "run identity"):
                study.analyze(data)
        data["runs"][0] = first
        second["training_schedule_sha256"] = third["training_schedule_sha256"]
        with self.assertRaisesRegex(ValueError, "unpaired"):
            study.analyze(data)
        first["training_schedule_sha256"] = third["training_schedule_sha256"]
        with self.assertRaisesRegex(ValueError, "unexpected training"):
            study.analyze(data)
        first["training_schedule_sha256"] = second["training_schedule_sha256"] = study.training_identity(
            first["training_seed"])
        third["training_schedule_sha256"] = first["training_schedule_sha256"]
        with self.assertRaisesRegex(ValueError, "reused"):
            study.analyze(data)

    def test_per_game_models_and_single_panel_blinding(self):
        data = fixture()
        diagnostic = study.validate_one(study.analyze(data))
        self.assertEqual(diagnostic["status"], "complete")
        self.assertNotIn("summary", diagnostic)
        self.assertNotIn("pairs", diagnostic)
        game = data["runs"][0]["games"][0]
        for key in ("checkpoint_sha256", "opponent_sha256", "opponent_checkpoint_sha256"):
            saved = game[key]
            game[key] = digest("unexpected")
            with self.assertRaisesRegex(ValueError, "game identity"):
                study.analyze(data)
            game[key] = saved

    def test_consistent_wrong_opponent_cannot_pass(self):
        data = fixture()
        for digest_value in (study.PRIOR_INPUTS["basilisk2"], study.REBOUND["basilisk1"]):
            data["opponent_checkpoint_sha256"] = digest_value
            for run in data["runs"]:
                run["opponent_checkpoint_sha256"] = digest_value
                for game in run["games"]:
                    game["opponent_checkpoint_sha256"] = digest_value
            with self.assertRaisesRegex(ValueError, "unexpected opponent checkpoint"):
                study.analyze(data)

    def test_failure_and_missing_run_have_no_aggregate(self):
        data = fixture()
        data["runs"].pop()
        data["runs"][0]["status"] = "stopped"
        data["runs"][0]["attempts"][0]["status"] = "stopped"
        report = study.analyze(data)
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(len(report["missing"]), 1)
        self.assertEqual(report["failed"][0][2], "stopped")
        self.assertNotIn("summary", report)
        data["runs"].append(data["runs"][0])
        with self.assertRaisesRegex(ValueError, "duplicate training"):
            study.analyze(data)

    def test_swaps_endings_and_starting_deals_are_mandatory(self):
        data = fixture()
        run = data["runs"][1]
        cases = run["games"]
        for changed in (cases[:-1], [dict(cases[0], ending="forfeit")] + cases[1:]):
            run["games"] = changed
            report = study.analyze(data)
            self.assertEqual(report["status"], "stopped")
            self.assertNotIn("summary", report)
        for changed in (cases + [cases[0]], [dict(cases[0], starting_player="p1")] + cases[1:],
                        [dict(cases[0], deal_seed=False)] + cases[1:],
                        [dict(cases[0], deal_sha256="")] + cases[1:],
                        [dict(cases[0], deal_sha256=digest("wrong"))] + cases[1:],
                        [dict(g, deal_sha256=digest("wrong")) for g in cases[:2]] + cases[2:]):
            run["games"] = changed
            with self.assertRaises(ValueError):
                study.analyze(data)

    def test_reused_weights_fail_even_with_different_seeds_and_publications(self):
        data = fixture()
        runs = data["runs"]
        starts = study.starting_parameters(reversed(runs))
        self.assertEqual([row[:2] for row in starts], study.schedule()["serial_order"])
        with self.assertRaisesRegex(ValueError, "entity embedding seed"):
            study.starting_parameters([runs[0], dict(runs[1], entity_embedding_seed=0), *runs[2:]])
        with self.assertRaisesRegex(ValueError, "missing starting learner"):
            study.starting_parameters(runs[:-1])
        with self.assertRaisesRegex(ValueError, "duplicate starting learner"):
            study.starting_parameters(runs[:-1] + [runs[0]])
        for digest_value in (study.FIXED_NET8_SHA, study.FIXED_NET8_SINGLE_ROUND_SHA):
            fixed = dict(runs[0], initial_parameters_sha256=digest_value,
                         regenerated_parameters_sha256=digest_value)
            with self.subTest(fixed=digest_value), self.assertRaisesRegex(ValueError, "fixed net-8 fixture"):
                study.starting_parameters([fixed] + runs[1:])
        for arm in study.ARMS:
            first, second = [r for r in runs if r["arm"] == arm][:2]
            original = second["initial_parameters_sha256"]
            second["initialization_seed"] = first["training_seed"]
            with self.assertRaisesRegex(ValueError, "initialization seed"):
                study.analyze(data)
            second["initialization_seed"] = second["training_seed"]
            for record in (second, second["attempts"][0]):
                record["initial_parameters_sha256"] = first["initial_parameters_sha256"]
            with self.assertRaisesRegex(ValueError, "loaded parameters"):
                study.analyze(data)
            second["regenerated_parameters_sha256"] = first["initial_parameters_sha256"]
            with self.assertRaisesRegex(ValueError, "reused starting parameters"):
                study.analyze(data)
            second["regenerated_parameters_sha256"] = original
            for record in (second, second["attempts"][0]):
                record["initial_parameters_sha256"] = original

    def test_every_attempt_counts_including_environmental_restarts(self):
        data = fixture()
        run = data["runs"][0]
        spent = study.analyze(data)["device_ms"]["total_ms"]
        void = dict(status="void", reason="environmental", elapsed_ms=42, receipt_sha256=digest("first"),
                    initial_parameters_sha256=digest("different start"))
        run["attempts"].insert(0, void)
        with self.assertRaisesRegex(ValueError, "starting parameters changed"):
            study.analyze(data)
        void["initial_parameters_sha256"] = run["initial_parameters_sha256"]
        self.assertEqual(study.analyze(data)["device_ms"]["total_ms"], spent + 42)
        data["preflight_ms"] += study.TOTAL_MS - spent
        self.assertEqual(study.analyze(data)["status"], "stopped")
        void["reason"] = "low_score"
        with self.assertRaisesRegex(ValueError, "unauthorized void"):
            study.analyze(data)
        run["attempts"].insert(0, void)
        with self.assertRaisesRegex(ValueError, "wrong attempt"):
            study.analyze(data)

    def test_no_cross_arm_copy_or_chosen_serial_order(self):
        data = fixture()
        first, second = data["runs"][:2]
        first["ordinal"] = second["ordinal"]
        with self.assertRaisesRegex(ValueError, "serial order"):
            study.analyze(data)
        first["ordinal"] = 0
        second["publications"] = first["publications"]
        with self.assertRaisesRegex(ValueError, "duplicate published"):
            study.analyze(data)

    def test_six_panel_binding_includes_the_entire_publication_history(self):
        panels = [study.analyze(fixture(b, o)) for b in ("games", "time") for o in study.OPPONENTS]
        combined = study.reconcile(panels)
        self.assertEqual(combined["status"], "complete")
        self.assertEqual(sum(p["primary"] for p in combined["panels"]), 1)
        self.assertEqual(combined, study.reconcile(panels[::-1]))
        for key in ("histories_sha256", "allocation_sha256", "protocol_sha256", "opponent_sha256",
                    "deals_sha256", "starting_parameters"):
            with self.assertRaises(ValueError):
                study.reconcile([dict(panels[0], **{key: digest("other")})] + panels[1:])
        with self.assertRaisesRegex(ValueError, "opponent identity reused"):
            study.reconcile([dict(p, opponent_sha256=digest("same")) for p in panels])
        with self.assertRaises(ValueError):
            study.reconcile(panels[:-1])

    def test_coincident_budgets_match_by_game_even_when_seat_totals_agree(self):
        def early_finish(budget, opponent, *, swap=False):
            data = fixture(budget, opponent)
            run = data["runs"][0]
            self.assertEqual(run["arm"], "net8")
            for pub in run["publications"]:
                pub["elapsed_ms"] = study.TIME_MS * pub["block"] // study.BLOCKS
            run["attempts"][0]["elapsed_ms"] = study.TIME_MS
            run["evaluated_checkpoint"] = run["publications"][-1]["checkpoint"]
            for game in run["games"]:
                game["checkpoint_sha256"] = run["evaluated_checkpoint"]
            # Identical matchup and learner seat, different deal seeds.
            run["games"][2 if swap else 0]["outcome"] = "win"
            if budget == "time":
                run["games"].reverse()
            return study.analyze(data)

        panels = [early_finish(b, o) for b in ("games", "time") for o in study.OPPONENTS]
        self.assertEqual(study.reconcile(panels)["status"], "complete")
        changed = early_finish("time", study.OPPONENTS[-1], swap=True)
        self.assertEqual(changed["pairs"][0]["matchups"], panels[-1]["pairs"][0]["matchups"])
        self.assertEqual(changed["summary"], panels[-1]["summary"])
        with self.assertRaisesRegex(ValueError, "different game outcomes"):
            study.reconcile([changed, *panels[:-1]])
