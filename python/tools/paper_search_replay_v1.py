"""Independently reconcile the public T512 demo, offline, using integer arithmetic."""

import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
import zipfile


ROOT = Path(__file__).resolve().parents[2]
RECEIPT = ROOT / "docs/reports/paper_search_replay_v1.json"
MEMBER = "search-game.json"


def check(ok, message):
    if not ok:
        raise ValueError(message)


def number(value, limit=2**32):
    check(type(value) is int and 0 <= value < limit, "index or count out of range")
    return value


def signed(value):
    check(isinstance(value, str) and str(int(value)) == value, "expected a decimal string")
    return int(value)


def redacted(board):
    players = board["players"]
    check(len(players) == 2 and all(p["hand"] == [] for p in players), "sampled hand present")


def root_digest(frame):
    """Rebuild the recording's verifySearchDigests result, including the executed action."""
    s = frame["search"]
    width = len(frame["actions"])
    check(len(s["stats"]) == width, "wrong root width")
    data = bytearray(struct.pack("<Q", width))
    visits = 0
    for i, stat in enumerate(s["stats"]):
        check(number(stat["index"]) == i, "root order differs")
        count, total = number(stat["visits"]), signed(stat["valueSum"])
        check(-2**63 <= total < 2**63, "root sum out of range")
        visits += count
        check(count or not total, "nonzero value for an unvisited row")
        mean = (abs(total) // count if count else 0) * (-1 if total < 0 else 1)
        check(signed(stat["meanValue"]) == mean, "mean differs")
        data.extend(struct.pack("<IIqq", i, count, total, mean))
    check(visits == number(s["simulations"]), "root visits differ")
    data.extend(struct.pack("<IIII", number(frame["executed"], width), number(s["transitions"]),
                            visits, number(s["nodes"])))
    digest = sha256(data).hexdigest()
    check(digest == s["digest"], "root digest differs")
    return digest


def replay(frame):
    """Replay the archived choices and leaf values, including paths with several successors."""
    s = frame["search"]
    r = s["replay"]
    check(r["schema"] == "mtg-kernel-search-replay/v2" and r["complete"] is True,
          "expected a complete replay with leaf identities")
    nodes, sims = r["nodes"], r["simulations"]
    check(nodes and len(nodes) == s["nodes"] and sims and len(sims) == s["simulations"],
          "replay size differs")
    check(frame["key"] == r["key"] and frame["key"]["actor"] == nodes[0]["actor"]
          and frame["actions"] == nodes[0]["actions"], "root mapping differs")
    paths = []
    for i, node in enumerate(nodes):
        actions = node["actions"]
        check(number(node["id"]) == i and actions and
              all(number(a["index"]) == j for j, a in enumerate(actions)), "bad node mapping")
        check(all(len(node[k]) == len(actions) for k in
                  ("priors", "children", "edgeVisits", "edgeValueSums")), "wrong row width")
        check(sum(number(p) for p in node["priors"]) == 1_000_000, "prior mass differs")
        paths.append([[0, 0, set()] for _ in actions])

    discovered = 1
    transitions = 0
    for ordinal, sim in enumerate(sims):
        choices, value = sim["choices"], signed(sim["value"])
        check(number(sim["ordinal"]) == ordinal and choices and choices[0]["node"] == 0,
              "bad simulation order")
        check(-10_000 <= value <= 10_000, "value out of range")
        previous = None
        for choice in choices:
            i = number(choice["node"], discovered)
            j = number(choice["action"], len(paths[i]))
            check(len(choice["scores"]) == len(paths[i]), "choice width differs")
            redacted(choice["board"])
            if previous is not None:
                previous[2].add(i)
            previous = paths[i][j]
            previous[0] += 1
            previous[1] += value  # All signed returns are already in the root actor's frame.
            transitions += 1
        redacted(sim["leaf"])
        if sim["reason"] == "expanded":
            check(number(sim["leafNode"], len(nodes)) == discovered, "bad expansion order")
            previous[2].add(discovered)
            discovered += 1
        else:
            check(sim["reason"] in ("coverage", "transition_budget") and sim["leafNode"] is None,
                  "unexpected leaf")
    check(discovered == len(nodes) and transitions == s["transitions"], "coverage differs")
    for i, (node, rows) in enumerate(zip(nodes, paths, strict=True)):
        # An expanded leaf gets a visit before its first action. The root starts at zero.
        check(number(node["visits"]) == sum(row[0] for row in rows) + int(i != 0),
              "node visits differ")
        for j, (count, total, children) in enumerate(rows):
            check(number(node["edgeVisits"][j]) == count
                  and signed(node["edgeValueSums"][j]) == total, "edge backup differs")
            actual = node["children"][j]
            check(len(children) == len(actual) and children == {number(x) for x in actual},
                  "successors differ")
            if i == 0:
                stat = s["stats"][j]
                check(count == stat["visits"] and total == signed(stat["valueSum"]),
                      "root backup differs")
    return {"id": frame["id"], "key": frame["key"], "digest": s["digest"],
            "simulations": len(sims), "transitions": transitions, "nodes": len(nodes),
            "action_rows": sum(map(len, paths)), "executed": frame["executed"]}


def work(frames):
    """Call counts for the pinned capture, after verifying all available replays."""
    simulations = nodes = transitions = extra = traced = 0
    for f in frames:
        s = f["search"]
        count, size, steps = number(s["simulations"]), number(s["nodes"]), number(s["transitions"])
        check(1 <= size <= count + 1 and 1 <= count <= steps, "impossible search work")
        simulations += count
        nodes += size
        transitions += steps
        if s.get("replay") is not None:
            # replay() only accepts expansion, coverage and budget leaves. All
            # three call the evaluator. The last two do not create a node.
            traced += 1
            extra += count + 1 - size
    return {"roots": len(frames), "root_rows": sum(len(f["actions"]) for f in frames),
            "direct_policy_calls": len(frames), "direct_search_transitions": 0,
            "replayed_roots": traced, "search_simulations": simulations,
            "search_transitions": transitions, "search_nodes": nodes,
            "search_evaluator_calls_min": nodes + extra,
            "search_evaluator_calls_max": len(frames) + simulations}


def reconcile(game):
    check(game["schema"] == "mtg-kernel-viewer-recording/v2" and game["complete"] is True
          and game["coverage"] == "every-step" and game["perspective"] == "p0",
          "expected the complete demo")
    frames = game["frames"]
    roots, traces, searched, replayed = [], [], [], []
    mismatches = []
    for i, f in enumerate(frames):
        check(f["id"] == f"d{i}" and bool(f["terminal"]) == (i == len(frames) - 1),
              "frame sequence differs")
        s, policy = f["search"], f["policy"]
        if s is None:
            check(policy is None, "unexpected policy without search")
            continue
        check(f["key"]["actor"] == "p0" and s["tier"] == "T512" and s["transitions"] == 512
              and s["stabilityHalves"] is False,
              "search profile differs")
        width = len(f["actions"])
        check(all(number(a["index"]) == j for j, a in enumerate(f["actions"])), "bad action order")
        masses = policy["masses"]
        check(policy["kind"] == "hamilton_q64" and len(masses) == width and
              sum(number(signed(m), 2**64 + 1) for m in masses) == 2**64, "policy mass differs")
        if number(policy["sampled"], width) != f["executed"]:
            mismatches.append(f["id"])
        roots.append(root_digest(f))
        searched.append(f)
        if s.get("replay") is not None:
            traces.append(replay(f))
            replayed.append(f)
    return {"identity": game["identity"], "decks": [p["deck"] for p in game["seats"]],
            "frames": len(frames), "terminal": frames[-1]["terminal"], "roots": len(roots),
            "root_rows": sum(len(f["actions"]) for f in searched),
            "matched_work": {"all": work(searched), "full_traces": work(replayed)},
            "ordered_root_sha256": sha256(bytes.fromhex("".join(roots))).hexdigest(),
            "executed_differs_from_policy_sample": mismatches, "replays": traces}


def verify(path):
    expected = json.loads(RECEIPT.read_bytes())
    data = path.read_bytes()
    check(sha256(data).hexdigest() == expected["release"]["sha256"],
          "release archive differs")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        payload = archive.read(MEMBER)
    check(sha256(payload).hexdigest() == expected["member_sha256"], "recording differs")
    report = reconcile(json.loads(payload))
    check(report == expected["result"], "reproduction differs")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    try:
        print(json.dumps(verify(parser.parse_args().archive), sort_keys=True, separators=(",", ":")))
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        parser.error(str(error))
