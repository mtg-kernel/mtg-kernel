"""Prepare or benchmark the two no-state-digest arms from a pinned q3c config.

Run bench under the host-slot guard with the same affinity on all four arms.
It exercises local persistent actors and writes only to a fresh scratch root.
"""
from __future__ import annotations

import argparse
import copy
import hashlib
import json
import os
from pathlib import Path
import resource
import signal
from statistics import median
import subprocess
import time


RELEASE_HEAD = "3cee6e662145116887d4fce23a52c20e927796c8"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def checked(pin):
    path = Path(pin["path"])
    require(path.is_absolute() and path.is_file() and not path.is_symlink()
            and sha(path) == pin["sha256"], f"input pin differs: {path}")
    return path


def read(path):
    return json.loads(path.read_bytes())


def write(path, value):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write("\n")


def timed(command, log):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    started = time.monotonic()
    with log.open("xb") as stream:
        code = subprocess.run(command, stdout=stream, stderr=subprocess.STDOUT).returncode
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return {"exit": code, "wall_seconds": time.monotonic() - started,
            "user_seconds": after.ru_utime - before.ru_utime,
            "system_seconds": after.ru_stime - before.ru_stime}


def convert(config, root, converter):
    result = copy.deepcopy(config)
    rows = [(result, "initial_source")] + [(row, "source") for row in result["opponents"]]
    receipts = {}
    for row, key in rows:
        original = row[key]
        for pin in (original["play_import"], original["checkpoint"]):
            checked(pin)
        source_key = hashlib.sha256(json.dumps(original, sort_keys=True).encode()).hexdigest()
        if source_key not in receipts:
            base_path = root / f"{source_key}.json"
            write(base_path, original)
            output = root / source_key
            receipt_path = root / f"{source_key}.log"
            meter = timed([str(converter), f"source={base_path}", f"out={output}"], receipt_path)
            require(meter["exit"] == 0, f"conversion failed: {receipt_path}")
            receipt = read(receipt_path)
            for name in ("source", "play_import", "conversion", "converted_checkpoint"):
                checked(receipt[name])
            require(receipt["record"]["base_checkpoint"] == original["checkpoint"]
                    and receipt["record"]["base_play_import"] == original["play_import"],
                    "conversion changed base provenance")
            receipts[source_key] = {"receipt": receipt, "timing": meter}
        row[key] = read(checked(receipts[source_key]["receipt"]["source"]))
    return result, receipts


def entered(args):
    source = Path(args.config).resolve(strict=True)
    require(sha(source) == args.config_sha256, "archived config pin differs")
    config = read(source)
    require(0 < args.updates <= len(config["iterations"]), "invalid update count")
    config["iterations"] = config["iterations"][:args.updates]
    require(all(len(row["episodes"]) == 120 for row in config["iterations"]),
            "expected q3c B120 slots")
    # The archived ledger is live-chain bookkeeping. Scratch contains the
    # exact selected games and cannot be stopped by the live ledger clock.
    config.pop("chain_ledger", None)
    config["record_format"] = args.record_format
    return config


def seed_schedule(config, index):
    namespace = f"q3c-step-e-nsd-v1/train/{index}"
    root_seed = int.from_bytes(hashlib.sha256(namespace.encode()).digest()[:8], "little") >> 1
    seeds = set()
    for update, row in enumerate(config["iterations"]):
        for slot, scheduled in enumerate(row["episodes"]):
            key = f"{namespace}/{root_seed}/{update}/{slot}"
            seed = int.from_bytes(hashlib.sha256(key.encode()).digest()[:8], "little") >> 1
            require(seed not in seeds, "training schedule seed collision")
            seeds.add(seed)
            scheduled["episode"]["seed"] = seed
    return root_seed


def document(path):
    payload = path.read_bytes()
    if payload.startswith(b"\x28\xb5\x2f\xfd"):
        payload = subprocess.check_output(["zstd", "-dc", "--", str(path)])
    return json.loads(payload)


def snapshot(root, config, *, opponent_models=None):
    completion = read(root / "completion.json")
    require(completion["complete"] and completion["completed_iterations"] == len(config["iterations"]),
            "run did not commit all planned updates")
    files, states, source_wall = {}, [], []
    provenance_wall = 0.0
    guard_started = time.monotonic()
    for index, (planned, pin) in enumerate(zip(config["iterations"], completion["iterations"], strict=True)):
        saved = read(checked(pin))
        collection = read(checked(saved["collection"]))
        update = read(checked(saved["update"]))
        source_wall.append(collection["collection_initialization_seconds"])
        states.append([update["before_state_sha256"], update["after_state_sha256"]])
        checkpoint = checked(update["checkpoint"])
        files[f"{index}/checkpoint"] = [sha(checkpoint), checkpoint.stat().st_size]
        attempt = checkpoint.parent.parent
        for name in ("collect-command.json", "update-command.json"):
            command_path = attempt / name
            files[f"{index}/{name}"] = [sha(command_path), command_path.stat().st_size]
        trajectories = collection["trajectories"]
        require(len(trajectories) == len(planned["episodes"]), "committed slot count differs")
        if "non_natural_ledger" in collection:
            ledger = checked(collection["non_natural_ledger"])
            files[f"{index}/non-natural"] = [sha(ledger), ledger.stat().st_size]
        by_id = {row["id"]: row["source"] for row in config["opponents"]}
        for slot, (expected, trajectory) in enumerate(zip(planned["episodes"], trajectories, strict=True)):
            path = checked(trajectory)
            files[f"{index}/{slot}"] = [trajectory["sha256"], path.stat().st_size]
            if opponent_models is not None:
                started = time.monotonic()
                episode = document(path)
                require(episode["episode"]["id"] == expected["episode"]["id"], "slot order differs")
                require(episode["input_contract"] == collection["input_contract"]
                        and episode["behavior_state_sha256"] == update["before_state_sha256"],
                        "trajectory contract or learner behavior differs")
                if expected["opponent"]["kind"] == "fixed":
                    learner_seat = expected["episode"]["learner_seat"]
                    behavior = episode["seat_behaviors"][1 - learner_seat]
                    opponent = by_id[expected["opponent"]["id"]]
                    require(behavior["source"] == opponent, "fixed-opponent source pin differs")
                    model = behavior["identity"]["model"]
                    require(model["feature_contract_digest"] == episode["feature_contract_digest"]
                            and model["feature_encoding_digest"] == episode["feature_encoding_digest"]
                            and model["model_parameter_sha256"] ==
                            opponent_models[opponent["play_import"]["sha256"]],
                            "fixed-opponent installed model or contract differs")
                else:
                    learner_seat = expected["episode"]["learner_seat"]
                    seats = episode["seat_behaviors"]
                    require(expected["opponent"]["kind"] == "current"
                            and episode["episode"]["opponent"] == collection["source"]
                            and seats[learner_seat] == seats[1 - learner_seat]
                            and seats[learner_seat]["source"] == collection["source"],
                            "current-self opponent behavior differs")
                provenance_wall += time.monotonic() - started
    manifest = read(root / "run.json")
    return {"artifacts": files, "state_pairs": states, "collection_initialization_seconds": source_wall,
            "guard_seconds": time.monotonic() - guard_started - provenance_wall,
            "provenance_seconds": provenance_wall, "git_commit": manifest["git_commit"],
            "tracked_tree_sha256": manifest["tracked_tree_sha256"]}


def run_arm(args, config, root, label, *, recover=False, opponent_models=None, trainer=None):
    output = root / "run"
    config = dict(config, output_directory=str(output))
    path = root / f"{label}.json"
    write(path, config)
    command = [str(trainer or args.trainer), str(path),
               "--persistent-actors", str(args.actors), str(args.preparers)]
    if recover:
        command_one = command[:-2] + ["1", "1"]
        with (root / f"{label}-interrupted.log").open("xb") as log:
            child = subprocess.Popen(command_one, stdout=log, stderr=subprocess.STDOUT)
            stage = output / "iterations/000000/attempt-000000/collect"
            try:
                deadline = time.monotonic() + 60
                while not next(stage.glob("episode-*.json"), None):
                    require(child.poll() is None and time.monotonic() < deadline, "no staged slot")
                    time.sleep(0.005)
            finally:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=10)
            require(child.returncode == -signal.SIGKILL and not (stage / "collection.json").exists(),
                    "kill did not interrupt a staged batch")
    log = root / f"{label}.log"
    meter = timed(command, log)
    require(meter["exit"] == 0, f"trainer failed: {label}.log")
    observed = snapshot(output, config, opponent_models=opponent_models)
    with log.open() as stream:
        events = (json.loads(line) for line in stream if line.startswith('{"adam_step"'))
        observed["scheduler"] = [event["scheduler_timing"] for event in events if "scheduler_timing" in event]
    require(len(observed["scheduler"]) == len(config["iterations"]), "scheduler timing is incomplete")
    games = len(config["iterations"]) * 120
    observed["meter"] = meter | {"committed_games": games, "cpu_seconds_per_game":
        (meter["user_seconds"] + meter["system_seconds"]) / games,
        "trainer_games_per_hour": 3600 * games / meter["wall_seconds"],
        "verified_games_per_hour": 3600 * games / (meter["wall_seconds"] + observed["guard_seconds"])}
    output.rename(root / label)
    return observed


def bench(args, legacy, converted, root, receipts):
    require(sorted(os.sched_getaffinity(0)) == args.cpus, "guest affinity differs from guarded claim")
    legacy_trainer = checked({"path": str(args.legacy_trainer), "sha256": args.legacy_sha256})
    results = {"affinity": args.cpus, "config_sha256": args.config_sha256,
               "trainer_sha256": sha(args.trainer), "converter_sha256": sha(args.converter),
               "record_format": args.record_format, "conversions": receipts, "runs": {}}
    runs = results["runs"]
    opponent_models = {row["receipt"]["play_import"]["sha256"]:
                       row["receipt"]["record"]["converted"]["model_parameter_sha256"]
                       for row in receipts.values()}
    for label, config in (("A1", legacy), ("B1", converted), ("B2", converted), ("A2", legacy)):
        runs[label] = run_arm(args, config, root, label,
                              opponent_models=opponent_models if label == "B1" else None)
        print(json.dumps({"arm": label} | runs[label]["meter"]), flush=True)
    for arm in ("A", "B"):
        for key in ("artifacts", "state_pairs"):
            require(runs[arm + "1"][key] == runs[arm + "2"][key], f"{arm} repeat differs: {key}")
    for label in ("A1", "B1", "B2", "A2"):
        require(runs[label]["git_commit"] == args.engine_head
                and runs[label]["tracked_tree_sha256"] == args.engine_tree_sha256,
                "candidate build source differs")
    runs["legacy_head"] = run_arm(args, legacy, root, "legacy_head", trainer=legacy_trainer)
    require(runs["legacy_head"]["git_commit"] == RELEASE_HEAD
            and runs["legacy_head"]["tracked_tree_sha256"] == args.legacy_tree_sha256,
            "release control build source differs")
    for key in ("artifacts", "state_pairs"):
        require(runs["legacy_head"][key] == runs["A1"][key], f"release control differs: {key}")
    results["legacy_trainer_sha256"] = args.legacy_sha256
    runs["recovery"] = run_arm(args, converted, root, "recovery", recover=True,
                               opponent_models=opponent_models)
    require(runs["recovery"]["state_pairs"] == runs["B1"]["state_pairs"], "recovery state differs")
    for slot in range(120):
        key = f"0/{slot}"
        require(runs["recovery"]["artifacts"][key] == runs["B1"]["artifacts"][key],
                f"recovery slot bytes differ: {slot}")
    mixed = copy.deepcopy(converted)
    mixed["opponents"][0]["source"] = legacy["opponents"][0]["source"]
    mixed_path = root / "mixed.json"
    write(mixed_path, dict(mixed, output_directory=str(root / "rejected")))
    mixed_log = root / "mixed.log"
    result = timed([str(args.trainer), str(mixed_path)], mixed_log)
    require(result["exit"] != 0 and "different no-state-digest contracts" in mixed_log.read_text()
            and not any((root / "rejected").glob("iterations/*/complete.json")),
            "mixed-contract source was not refused")
    results["mixed_contract_rejected"] = True
    results["median_cpu_seconds_per_game"] = {
        arm: median(runs[arm + str(i)]["meter"]["cpu_seconds_per_game"] for i in (1, 2))
        for arm in ("A", "B")}
    write(root / "result.json", results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("prepare", "bench"))
    parser.add_argument("--config", required=True)
    parser.add_argument("--config-sha256", required=True)
    parser.add_argument("--converter", type=Path, required=True)
    parser.add_argument("--trainer", type=Path, required=True)
    parser.add_argument("--legacy-trainer", type=Path)
    parser.add_argument("--legacy-sha256")
    parser.add_argument("--legacy-tree-sha256")
    parser.add_argument("--engine-head")
    parser.add_argument("--engine-tree-sha256")
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--updates", type=int, default=4)
    parser.add_argument("--record-format", choices=("auto", "v1"), default="v1")
    parser.add_argument("--actors", type=int, default=12)
    parser.add_argument("--preparers", type=int, default=12)
    parser.add_argument("--cpus", type=lambda value: [int(x) for x in value.split(",")])
    parser.add_argument("--seed-index", type=int, choices=range(16))
    args = parser.parse_args()
    root = args.scratch.resolve()
    if args.mode == "bench":
        require(all((args.legacy_trainer, args.legacy_sha256, args.legacy_tree_sha256,
                     args.engine_head, args.engine_tree_sha256)),
                "benchmark needs the 3cee6e662 release binary pin and both source pins")
        checked({"path": str(args.legacy_trainer), "sha256": args.legacy_sha256})
        require(sorted(os.sched_getaffinity(0)) == args.cpus, "guest affinity differs from guarded claim")
        require(args.seed_index is None, "benchmark must preserve the archived seeds")
    legacy = entered(args)
    root_seed = seed_schedule(legacy, args.seed_index) if args.seed_index is not None else None
    root.mkdir()
    converted, receipts = convert(legacy, root, args.converter.resolve(strict=True))
    write(root / "conversions.json", receipts)
    if args.mode == "prepare":
        pins = {}
        for name, config in (("legacy", legacy), ("converted", converted)):
            path = root / f"{name}.json"
            write(path, dict(config, output_directory=str(root / name)))
            subprocess.run([str(args.trainer), "--validate-config", str(path)], check=True)
            pins[name] = {"path": str(path), "sha256": sha(path)}
        write(root / "prepared.json", {"configs": pins, "seed_index": args.seed_index,
                                       "root_seed": root_seed, "trainer_sha256": sha(args.trainer),
                                       "converter_sha256": sha(args.converter)})
    else:
        bench(args, legacy, converted, root, receipts)


if __name__ == "__main__":
    main()
