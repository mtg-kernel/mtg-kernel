"""Check the public Spy cache pair offline. No gameplay, model or timing."""

import argparse
from collections import Counter
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
import sys
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paper_search_replay_v1 import RECEIPT, check, number, redacted, root_digest


def without(row, *keys):
    return {k: v for k, v in row.items() if k not in keys}


def events(sim, other, counts):
    """Match a whole attempt, including any final decision past the move budget."""
    check(without(sim, "inference") == without(other, "inference"), "sampled path changed")
    a, b = sim["inference"], other["inference"]
    codes, tail = a["codes"], a["unapplied"]
    check(tail is (sim["reason"] == "truncated") and b["unapplied"] is tail
          and len(codes) == len(sim["rollout"]) + int(tail)
          and (not tail or codes[-1] in "mh"), "unapplied decision differs")
    check(set(codes) <= set("ufmh") and codes.replace("m", "x").replace("h", "x") == b["codes"]
          and a["groups"] == b["groups"] and b["cacheBytes"] == [], "input stream differs")
    calls = (c for c in codes if c in "mh")
    for code, group, size in zip(calls, a["groups"], a["cacheBytes"], strict=True):
        number(size, 64 * 2**20 + 1)
        seen = counts["groups"]
        if number(group, seen + 1) == seen:
            check(code == "m", "hit on first use")
            counts["groups"] += 1
    counts.update(codes)
    counts["unapplied"] += int(tail)
    counts["moves"] += len(sim["rollout"])
    return [m for m, c in zip(sim["rollout"], codes) if c == "u"]


def check_totals(block, pair_sha, counts, cached):
    requests = counts["h"] + counts["m"]
    hits = counts["h"] if cached else 0
    mode = "cache" if cached else "uncached"
    check(block["schema"] == "mtg-kernel-uct-inference/v1" and block["mode"] == mode
          and block["budgetBytes"] == (64 * 2**20 if cached else None)
          and block["groups"] == counts["groups"], "inference profile differs")
    check(block["totals"] == dict(requests=requests, forwards=requests - hits, hits=hits,
                                  misses=counts["m"] if cached else 0,
                                  forced=counts["f"], uct=counts["u"]), "call totals differ")
    other_hits = counts["h"] - hits
    check(block["paired"] == dict(mode="uncached" if cached else "cache", sourceSha256=pair_sha,
                                  requests=requests, forwards=requests - other_hits, hits=other_hits),
          "paired summary differs")


def root(frame, other, on_sha, off_sha):
    search = frame["search"]
    a, b = search["uctReplay"], other["search"]["uctReplay"]
    check(search["algorithm"] == "persistent-uct" and frame["key"]["actor"] == "p0"
          and a["schema"] == "mtg-kernel-uct-search-replay/v1"
          and without(search, "uctReplay") == without(other["search"], "uctReplay")
          and without(a, "simulations", "inference") == without(b, "simulations", "inference"),
          "search or tree changed")
    nodes = a["nodes"]
    visits = [[0] * len(n["actions"]) for n in nodes]
    wins = [[0] * len(n["actions"]) for n in nodes]
    counts = Counter()
    for board in a["boards"]:
        redacted(board)
    for i, (sim, twin) in enumerate(zip(a["simulations"], b["simulations"], strict=True)):
        moves = events(sim, twin, counts)
        reason = sim["reason"]
        check(number(sim["ordinal"]) == i and reason in ("truncated", "win", "natural_nonwin")
              and sim["backedUp"] is (reason != "truncated"), "attempt status differs")
        if sim["backedUp"]:
            check(sim["terminal"] == {"kind": "Natural terminal",
                                      "winner": "p0" if reason == "win" else "p1"},
                  "terminal and backup disagree")
        else:
            check(i == len(a["simulations"]) - 1 and sim["terminal"] is None,
                  "unexpected incomplete attempt")
        check(sim["choices"] and sim["choices"][0]["node"] == 0, "missing root")
        parent = None
        for edge, move in zip(sim["choices"], moves, strict=True):
            j = number(edge["node"], len(nodes))
            node = nodes[j]
            index = number(edge["action"], len(visits[j]))
            action = a["actions"][number(move[4], len(a["actions"]))]
            check(node["parent"] == parent and move[:4] == [0, edge["step"], edge["physical"], edge["substep"]]
                  and number(edge["live"], len(visits[j])) == action["index"], "tree move differs")
            # The exported root has richer labels. Its live order and menu
            # are checked below. Interior rows share the rollout labels.
            canonical = node["actions"][index]
            check(canonical["kind"] == action["kind"]
                  and (not j or canonical["label"] == action["label"]), "tree action differs")
            # Interior visits can have a different live order from the first visit.
            counts["remapped"] += node["liveOrder"][index] != edge["live"]
            if sim["backedUp"]:
                visits[j][index] += 1
                wins[j][index] += reason == "win"
            parent = [j, index]

    table = bytearray()
    for j, node in enumerate(nodes):
        total = sum(visits[j])
        width = len(visits[j])
        check(number(node["id"]) == j and node["actor"] == "p0"
              and sorted(node["liveOrder"]) == list(range(width))
              and [r["index"] for r in node["actions"]] == list(range(width))
              and node["visits"] == total and node["committed"] is bool(total)
              and (node["edgeVisits"], node["edgeWins"]) == (visits[j], wins[j]), "backup differs")
        table.extend(struct.pack("<IIII", j, int(node["committed"]), total, width))
        for count, won in zip(visits[j], wins[j], strict=True):
            table.extend(struct.pack("<II", count, won))
    check(sha256(table).hexdigest() == a["tableDigest"], "UCT table digest differs")
    check(sum(n["committed"] for n in nodes) == search["nodes"]
          and counts["moves"] == search["transitions"]
          and sum(visits[0]) == search["simulations"] == len(a["simulations"]) - counts["unapplied"],
          "work totals differ")
    check(len(frame["actions"]) == len(visits[0]), "root width differs")
    for j, live in enumerate(nodes[0]["liveOrder"]):
        stat = search["stats"][live]
        check(nodes[0]["actions"][j] == dict(frame["actions"][live], index=j)
              and visits[0][j] == stat["visits"]
              and str(1_000_000 * wins[0][j]) == stat["valueSum"], "root mapping differs")
    check_totals(a["inference"], off_sha, counts, True)
    check_totals(b["inference"], on_sha, counts, False)
    return dict(frame=frame["id"], root_sha256=root_digest(frame), table_sha256=a["tableDigest"],
                node_rows=len(nodes), committed_nodes=search["nodes"],
                action_rows=sum(map(len, visits)), completed=sum(visits[0]),
                wins=sum(wins[0]), transitions=counts["moves"], unapplied=counts["unapplied"],
                tree_moves=counts["u"], forced=counts["f"], changed_tree_indices=counts["remapped"],
                groups=counts["groups"], uncached_forwards=counts["h"] + counts["m"],
                cached_forwards=counts["m"], hits=counts["h"])


def binding(frame, roots, on_sha, off_sha, other):
    source, twin = frame["decisionSource"], other["decisionSource"]
    life = frame["searchLifecycle"]
    root_id = life["root"]
    replay = roots[root_id]
    new = root_id == frame["id"]
    check(source["artifactSha256"] == on_sha and twin["artifactSha256"] == off_sha
          and without(source, "artifactSha256") == without(twin, "artifactSha256")
          and source["root"] == root_id and source["treeDigest"] == replay["treeDigest"]
          and source["kind"] == ("search-root" if new else "search-continuation")
          and life["mode"] == ("new-search" if new else "reuse"), "execution binding differs")
    node = replay["nodes"][number(life["node"], len(replay["nodes"]))]
    edge = number(life["action"], len(node["actions"]))
    canonical = node["actions"][edge]
    live = frame["actions"][number(frame["executed"], len(frame["actions"]))]
    check(node["committed"] and life["backups"] == node["edgeVisits"][edge]
          and live["index"] == frame["executed"]
          and (not new or (life["node"] == 0 and node["liveOrder"][edge] == frame["executed"]))
          and canonical["kind"] == live["kind"] and sorted(canonical["refs"]) == sorted(live["refs"]),
          "live action or object references differ")
    if node["liveOrder"][edge] != frame["executed"]:
        return dict(frame=frame["id"], root=root_id, node=life["node"], canonical=edge,
                    first_live=node["liveOrder"][edge], actual_live=frame["executed"])
    return None


def compare(on, off):
    check(on["schema"] == "mtg-kernel-viewer-recording/v4" and on["complete"] is True
          and on["coverage"] == "every-step" and on["perspective"] == "p0", "wrong capture")
    exclusions = ("id", "title", "description", "identity", "frames", "bookmarks")
    check(without(on, *exclusions) == without(off, *exclusions)
          and without(on["identity"], "sourceSha256") == without(off["identity"], "sourceSha256"),
          "game identities differ")
    on_sha, off_sha = (g["identity"]["sourceSha256"] for g in (on, off))
    roots, reports, changed = {}, [], []
    bound = 0
    for i, (a, b) in enumerate(zip(on["frames"], off["frames"], strict=True)):
        check(a["id"] == f"d{i}" and a["key"]["step"] == i
              and a["board"]["players"][1]["hand"] == []
              and without(a, "search", "decisionSource") == without(b, "search", "decisionSource")
              and ("decisionSource" in a) == ("decisionSource" in b)
              and (a["search"] is None) == (b["search"] is None), "recorded frame changed")
        if a["search"] is not None:
            check("decisionSource" in a, "unbound search")
            reports.append(root(a, b, on_sha, off_sha))
            roots[a["id"]] = a["search"]["uctReplay"]
        if "decisionSource" in a:
            bound += 1
            moved = binding(a, roots, on_sha, off_sha, b)
            if moved:
                changed.append(moved)
    check(reports and on["frames"][-1]["terminal"]["kind"] == "Natural terminal", "missing game")
    return dict(identity=on["identity"], uncached_source_sha256=off_sha, binding=on["executionBinding"],
                decks=[s["deck"] for s in on["seats"]], frames=len(on["frames"]),
                terminal=on["frames"][-1]["terminal"], reuses=bound - len(reports),
                changed_live_indices=changed, searches=reports)


def verify(path):
    release = json.loads(RECEIPT.read_bytes())["release"]
    data = path.read_bytes()
    check(sha256(data).hexdigest() == release["sha256"], "wrong archive")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        games = []
        for mode in ("on", "off"):
            game_id = f"spy-cache-{mode}"
            payload = archive.read(game_id + ".json")
            game = json.loads(payload)
            check(game["id"] == game_id, "unexpected recording")
            games.append(game)
    return compare(*games)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    try:
        print(json.dumps(verify(parser.parse_args().archive), separators=(",", ":"), sort_keys=True))
    except (OSError, ValueError, IndexError, KeyError, TypeError, struct.error, zipfile.BadZipFile) as exc:
        parser.error(str(exc))
