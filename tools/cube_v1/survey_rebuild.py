"""Rebuild a survey pool and deal from the recorded inputs."""

import argparse
import hashlib
import os
import sys
import shutil
import uuid
from pathlib import Path

if __package__:
    from . import survey_common as c
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import survey_common as c


def prior_pairs(path, sha):
    report = c.read(path, sha)
    c.keys(report, "deal_sha256 pool_sha256 decks_sha256 games reference_card_ids_sha256 "
           "pairs earlier", "rebuild")
    for key in ("deal_sha256", "pool_sha256", "decks_sha256"):
        c.hex_digits(report[key])
    if report["reference_card_ids_sha256"] is not None:
        c.hex_digits(report["reference_card_ids_sha256"])
    for item in c.array(report["earlier"]):
        c.hex_digits(item)
    pairs = [c.hex_digits(x) for x in c.array(report["pairs"])]
    c.check(len(pairs) == len(set(pairs)) == c.number(report["games"], 1, 100000),
            "format", "earlier pairs")
    return pairs


def write_decks(path, data, seen):
    dealer = c.Dealer(data)
    names = {row["id"]: row["name"] for row in data.pool["rows"] + data.pool["basics"]}
    pairs = []
    sha = hashlib.sha256()
    with c.output_stream(path) as output:
        for index in range(data.deal["count"]):
            row = dealer.row(index)
            decks = row["episode"]["selected"]
            pair = sorted(sorted(names[n] for n in deck["mainboard"]) for deck in decks)
            key = c.digest(c.encode(pair))
            c.check(key not in seen, "format", f"repeated pair at index {index}")
            seen.add(key)
            pairs.append(key)
            raw = (b"\n" if index else b"") + c.encode(row)
            output.write(raw)
            sha.update(raw)
    return pairs, sha.hexdigest()


def rebuild(path, sha, out, earlier):
    c.check(not os.path.lexists(out), "file_set", "output exists")
    data = c.inputs(path, sha, rebuild=True)
    seen = set()
    for report, previous in earlier:
        seen.update(prior_pairs(report, previous))
    # Use the parent's normal access rules for the published directory.
    stage = out.parent / f".rebuild-{uuid.uuid4().hex}"
    stage.mkdir()
    try:
        pool = c.encode(data.pool)
        (stage / "pool.json").write_bytes(pool)
        pairs, decks_sha = write_decks(stage / "decks.jsonl", data, seen)
        ref = data.deal["reference_card_ids"]
        report = dict(schema="cube_survey_rebuild/v1", deal_sha256=sha, pool_sha256=c.digest(pool),
                      decks_sha256=decks_sha, games=len(pairs), pairs=pairs,
                      reference_card_ids_sha256=ref and ref["sha256"],
                      earlier=[s for _, s in earlier])
        (stage / "rebuild.json").write_bytes(c.encode(report))
        c.check(not os.path.lexists(out), "file_set", "output exists")
        stage.rename(out)
    except BaseException:
        shutil.rmtree(stage)
        raise


def main(argv=None):
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("deal", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("out", type=Path)
    parser.add_argument("--earlier", nargs="+", action="extend", default=[])
    args = parser.parse_args(argv)
    if len(args.earlier) % 2:
        parser.error("expected REPORT SHA256 pairs")
    try:
        earlier = [(Path(p), sha) for p, sha in zip(args.earlier[::2], args.earlier[1::2])]
        rebuild(args.deal, args.sha256, args.out, earlier)
    except c.Refusal as exc:
        print(f"{exc.code}: {exc}", file=sys.stderr)
        return 2
    except (OSError, KeyError, TypeError, ValueError, RecursionError) as exc:
        print(f"format: {type(exc).__name__} reading or writing deal", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
