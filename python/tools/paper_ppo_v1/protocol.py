"""The registered schedules and the private parent/collector pipe.

No model imports. Checking the first packet is safe without a Torch installation.
"""

from dataclasses import dataclass
from hashlib import sha256
import json
from pathlib import Path
from struct import pack, unpack_from
import subprocess

import environment_randomization_v2_reference as environment
import paper_paired_ppo_v1 as study
import paper_ppo_episodes_v1 as episodes
from paper_paired_ppo_v1 import canonical, require

SCHEMA = "kernel-paper-ppo/v1"
MAX_PACKET = 128 << 20
GRAPH = ("ids", "values", "edge_child", "edge_parent", "edge_label", "candidates")
FLOATS = ("state", "object_features", "edge_features", "action_features", "action_ref_features")
INTS = ("object_card_ids", "object_groups", "edge_source_indices", "edge_target_indices",
        "action_ref_action_indices", "action_ref_node_indices")


def _opening(episode):
    # The native struct preserves field order and omits defaults. Combat
    # and opponent describe the policy, outside this pre-advance receipt.
    native = {key: value for key, value in episode.items() if key not in ("combat_decisions", "opponent")}
    raw = json.dumps(native, separators=(",", ":")).encode()
    seats = []
    for i, deck in enumerate(episode["registered"]):
        seed = environment.derive_seed(episode["seed"], f"p{i}", "initial-library-shuffle", 0)
        cards = environment.permutation_for(seed, deck["mainboard"])
        seats.append([cards[:7], cards[7:]])
    return dict(episode_sha256=sha256(raw).hexdigest(), deal_seed=episode["seed"],
                starting_player=episode["starting_player"], learner_seat=episode["learner_seat"],
                deal_sha256=sha256(canonical(seats).encode()).hexdigest())


@dataclass(frozen=True)
class Entry:
    opponent: str
    combat: tuple[str, str]
    decks: tuple[str, str]
    opening: dict


@dataclass(frozen=True)
class Schedule:
    config: dict
    entries: list[Entry]

    @classmethod
    def training(cls, arm, seed, block, sources, g115, width):
        spec = episodes.Episodes().training(arm, seed, block, sources, g115)
        require(spec["learning_rate"] == 0.0001 and spec["value_coefficient"] == 0.5
                and spec["loss_selection"] == dict(kind="gae_advantage_value_v1", gamma=1.0,
                                                   entropy_coefficient=0.0, **{"lambda": 0.9})
                and spec["max_non_natural_episode_fraction"] == 0, "changed training settings")
        iteration, = spec["iterations"]
        require(len(iteration["episodes"]) == study.GAMES, "expected one complete paper block")
        pairs = ((row["episode"], row["opponent"].get("id", "current").removesuffix("-block"))
                 for row in iteration["episodes"])
        return cls._build(arm, dict(kind="training", training_seed=seed, block=block), width, pairs)

    @classmethod
    def development(cls, arm, name, source, seat, width):
        spec = episodes.Episodes().development(arm, name, source, seat)
        require(len(spec["episodes"]) == 972 and spec["max_non_natural_episode_fraction"] == 0,
                "wrong development half")
        return cls._build(arm, dict(kind="development", opponent=name, seat=seat), width,
                          ((e, name) for e in spec["episodes"]))

    @classmethod
    def _build(cls, arm, job, width, pairs):
        require(type(width) is int and 1 <= width <= 256, "invalid collector width")
        schedule = sha256()
        entries = []
        for e, role in pairs:
            combat = e.get("combat_decisions", "legacy")
            modes = (combat, combat) if isinstance(combat, str) else tuple(combat)
            labels = [d["label"] for d in e["registered"]]
            row = [e["id"], e["seed"], e["starting_player"], e["learner_seat"], labels, role, modes]
            schedule.update((canonical(row) + "\n").encode())
            entries.append(Entry(role, modes, tuple(label.split("/")[0] for label in labels), _opening(e)))
        return cls(dict(schema=SCHEMA, arm=arm, job=job, width=width, schedule_sha256=schedule.hexdigest()), entries)


def framed(record):
    data = canonical(record).encode()
    require(0 < len(data) <= 16 << 20, "oversize collector request")
    return pack("<I", len(data)) + data


def _exact(reader, n):
    require(type(n) is int and 0 <= n <= MAX_PACKET, "invalid packet size")
    data = reader.read(n)
    require(len(data) == n, "incomplete collector packet")
    return data


def read(reader):
    length, = unpack_from("<I", _exact(reader, 4))
    raw = _exact(reader, length)
    header = json.loads(raw)
    require(type(header) is dict, "invalid collector header")
    payload = _exact(reader, header.get("bytes", 0))
    h = sha256(raw)
    h.update(payload)
    return header, payload, h.hexdigest()


def packet_arrays(rows, payload):
    """Yield byte slices local to each row. No retained reference to the other players' input."""
    offset = 0
    for row in rows:
        arrays = {}
        for name in GRAPH if row["head"] is not None else FLOATS + INTS:
            require(offset + 4 <= len(payload), "missing array")
            count, = unpack_from("<I", payload, offset)
            offset += 4
            end = offset + count * (8 if name in INTS else 4)
            require(end <= len(payload), "short array")
            arrays[name] = payload[offset:end]
            offset = end
        yield arrays
    require(offset == len(payload), "trailing collector bytes")


def check_menu(entry, row):
    seat = row["actor"]
    require(type(seat) is int and seat in (0, 1), "wrong acting seat")
    role = "current" if seat == entry.opening["learner_seat"] else entry.opponent
    require(row["role"] == role, "policy and physical seat disagree")
    require(type(row["actions"]) is int and row["actions"] > 0, "empty action menu")
    if entry.combat[seat] == "xmage":
        require(type(row["head"]) is int and row["head"] in (0, 1, 3, 4, 5), "invalid graph head")
    else:
        require(row["head"] is None, "expected FlatV4")


def check_first(executable, plan):
    """One native packet of actual initial menus. No score, action or result."""
    import io

    data = subprocess.run([str(Path(executable).resolve(strict=True)), "--check-paper-ppo-v1"],
                          input=framed(plan.config), stdout=subprocess.PIPE, check=True, timeout=120).stdout
    reader = io.BytesIO(data)
    header, payload, request = read(reader)
    require(not reader.read(1) and header["round"] == 0 and header["selected"] == []
            and len(header["rows"]) == plan.config["width"], "bad first packet")
    rows = header["rows"]
    for i, (row, arrays) in enumerate(zip(rows, packet_arrays(rows, payload), strict=True)):
        require(row["game"] == i and row["step"] == row["physical"] == row["substep"] == 0,
                "first prompt differs")
        check_menu(plan.entries[i], row)
        if row["head"] is None:
            require(len(arrays["action_features"]) == row["actions"] * 195 * 4, "flat menu width")
        else:
            require(len(arrays["candidates"]) == row["actions"] * 4, "graph menu width")
    return request, rows, payload
