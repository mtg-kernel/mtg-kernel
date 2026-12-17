"""Expand RL 06 schedule entries into native episode inputs, offline.

The returned fragments have no launcher, backend, output path or worker
allocation. The paper_ppo_v1 trainer binds per-seat combat to the schedule.
See docs/research/paper_ppo_episodes_v1.md before using any fragment.
"""

from copy import deepcopy
from hashlib import sha256

import nine_deck_baseline_v1 as registered
import paper_paired_ppo_v1 as study


def reproduce_seeded_net8(training_seed, request, manifest, payload):
    """Repeat a trusted V4 CPU start in its original checkout and runtime.

    This checks the seeded alternative to the historical fixed fixture. Run
    in a fresh verifier process, never on a live scoring or training server.
    """
    from mtg_kernel_rl import features_v7, phase1_fresh_initialization_v1 as fresh
    from paper_ppo_bindings_v1 import TARGET_DB

    request = fresh.validate_request_v1(request)
    target = request["target"]
    study.require(type(training_seed) is int and training_seed == request["base_seed"],
                  "wrong net-8 base seed")
    study.require(target["card_db_hash"] == TARGET_DB
                  and target["registry"]["sha256"] == study.CARDS_SHA
                  and target["feature_contract_digest"] == features_v7.feature_contract_fingerprint()
                  and target["feature_encoding_digest"] == features_v7.encoding_contract_fingerprint(),
                  "expected the registered Pauper V4 target")
    expected = fresh.generate_initialization_v1(request)
    study.require(expected == (manifest, payload), "net-8 initialization does not reproduce")
    return sha256(payload).hexdigest()


def _fixed(name, source):
    study.require(name in study.OPPONENTS, "unknown development opponent")
    checkpoint = source.get("checkpoint")
    study.require(isinstance(checkpoint, dict) and checkpoint.get("sha256") == study.REBOUND[name],
                  "wrong rebound opponent checkpoint")
    return deepcopy(source)


class Episodes:
    """One checked-in development pool. Source dictionaries stay with the collector."""

    def __init__(self):
        self.plan = study.schedule()
        self.decks = dict(zip(self.plan["decks"], registered.load_decks(
            study.ROOT / "data/runtime_decks_v1.json"), strict=True))

    def _episode(self, key, own, other, seed, first, seat, arm, against_learner):
        # Both arrays are indexed by physical seat, including their 15-card sideboards.
        decks = [self.decks[own], self.decks[other]]
        if seat:
            decks.reverse()
        episode = {
            "id": key, "seed": seed, "starting_player": first, "learner_seat": seat,
            # A mirror refers to the same source twice. Copy seats separately.
            "registered": [deepcopy(d) for d in decks],
            "selected": [deepcopy(d) for d in decks], "postboard": False,
            "max_physical_decisions": self.plan["max_physical_decisions"],
            "max_policy_steps": self.plan["max_policy_steps"],
        }
        if arm == "entities":
            # Current and previous use the same architecture. All three release
            # opponents use legacy combat, regardless of which seat starts.
            modes = ["legacy", "legacy"]
            modes[seat] = "xmage"
            episode["combat_decisions"] = "xmage" if against_learner else modes
        return episode

    def training(self, arm, training_seed, block, sources, g115):
        """One synchronized update. sources[seed, arm, 0] is the fresh model.

        Positive indices name completed block endpoints, including optimizer
        state. The harness authenticates model sources and actual policy use.
        """
        study.require(arm in study.ARMS and type(training_seed) is int
                      and training_seed in self.plan["training_seeds"], "unknown arm or training seed")
        study.require(type(block) is int and 1 <= block <= study.BLOCKS, "bad training block")
        current = sources[training_seed, arm, block - 1]
        previous = sources[training_seed, arm, max(0, block - 2)]
        fixed = _fixed("g115", g115)
        names = self.plan["decks"]
        entries = []
        for i, (a, b, seed, first, role) in enumerate(study.training_block(training_seed, block)):
            for seat in (0, 1):
                key = f"rl06-t{training_seed}-b{block:02d}-u{i:03d}-s{seat}"
                episode = self._episode(key, names[a], names[b], seed, first, seat, arm,
                                        role != "g115")
                opponent = {
                    "current": {"kind": "current"},
                    "previous": {"kind": "fixed", "id": "previous-block"},
                    "g115": {"kind": "fixed", "id": "g115"},
                }[role]
                entries.append({"episode": episode, "opponent": opponent})
        study.require(len(entries) == study.GAMES, "incomplete collection")
        return {
            "initial_source": deepcopy(current),
            "opponents": [{"id": "g115", "source": fixed},
                          {"id": "previous-block", "source": deepcopy(previous)}],
            "iterations": [{"episodes": entries}],
            "learning_rate": 0.0001, "value_coefficient": 0.5,
            "loss_selection": {"kind": "gae_advantage_value_v1", "gamma": 1.0,
                               "lambda": 0.9, "entropy_coefficient": 0.0},
            # The baseline's 0.2 would replace capped episodes using new deal seeds.
            "max_non_natural_episode_fraction": 0.0,
        }

    def development(self, arm, name, opponent, seat):
        """The 972 public development cases for one physical learner seat."""
        study.require(arm in study.ARMS and type(seat) is int and seat in (0, 1), "bad arm or seat")
        fixed = _fixed(name, opponent)
        entries = []
        for i, (own, other, seed, learner, starter) in enumerate(study.panel(self.plan["decks"])):
            if learner == f"p{seat}":
                episode = self._episode(f"rl06-dev-{name}-{i:04d}", own, other, seed,
                                        int(starter[1]), seat, arm, False)
                episode["opponent"] = deepcopy(fixed)
                entries.append(episode)
        return {"episodes": entries, "max_non_natural_episode_fraction": 0.0}
