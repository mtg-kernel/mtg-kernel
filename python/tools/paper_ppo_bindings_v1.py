"""Check prospective RL 06 opponents from local release folders. No output weights."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paper_paired_ppo_v1 import CARDS_SHA, OPPONENTS, PRIOR_INPUTS, REBOUND, ROOT, canonical, require

RELEASE_DB = "064a7c989255ab3c"
TARGET_DB = "0777a48028de38d7"
INITIAL = "766f884845801d3f1b115c7bc1e0b331f2ed532bc6304e2e37f84144d6ad700c"
TARGET_INITIAL = "37203d80c4aabfd02999dbac52ebefa268c94ae9b215b2ee953bd78c9e63aa8e"
PARAMETERS = "560602d196bd899c489a331ac7cb21e8673471d2e997559fbc5c605a9956f911"


def digest(data):
    return sha256(data).hexdigest()


def identical_elsewhere(before, after, changes):
    """Equality after exactly the allowed, fixed-length substitutions, down to the last byte."""
    for old, new, n in changes:
        require(before.count(old.encode("ascii")) == n, "unexpected number of source identifiers")
        before = before.replace(old.encode("ascii"), new.encode("ascii"))
    require(before == after, "non-binding bytes changed")


def derive(initial, parameters, checkpoint):
    manifest = json.loads(initial)
    state = json.loads(checkpoint)
    target = manifest["target"]
    origin = state["source_import"]
    require(target["registry"]["sha256"] == origin["destination_registry_sha256"] == CARDS_SHA
            and target["registry_card_count"] == origin["destination_card_count"] == 192,
            "registry differs")
    require(target["card_db_hash"] == state["card_db_hash"] == origin["destination_card_db_hash"]
            == RELEASE_DB and origin["initialization_manifest_sha256"] == digest(initial),
            "release binding differs")
    require(manifest["payload"]["sha256"] == origin["initial_weights_sha256"] == digest(parameters)
            and manifest["payload"]["bytes"] == len(parameters), "initial parameters differ")
    for key in ("feature_contract_digest", "feature_encoding_digest"):
        require(state[key] == origin[key] == target[key], "feature binding differs")
    for key in ("feature_descriptor_sha256", "features_source_sha256"):
        require(origin[key] == target[key], "feature source differs")

    # The initializer sorts keys and ends in LF. The checkpoint preserves field order without LF.
    target["card_db_hash"] = TARGET_DB
    updated = (json.dumps(manifest, separators=(",", ":"), sort_keys=True) + "\n").encode()
    identical_elsewhere(initial, updated, [(RELEASE_DB, TARGET_DB, 1)])
    state["card_db_hash"] = origin["destination_card_db_hash"] = TARGET_DB
    origin["initialization_manifest_sha256"] = digest(updated)
    output = json.dumps(state, separators=(",", ":")).encode()
    identical_elsewhere(checkpoint, output, [(RELEASE_DB, TARGET_DB, 2), (digest(initial), digest(updated), 1)])
    return {"initialization_sha256": digest(updated), "checkpoint_sha256": digest(output),
            "release_sha256": digest(checkpoint), "stored_state_sha256": state["state_sha256"],
            "adam_step": state["adam_step"]}


def verify(name, folder):
    def read(file, expected):
        data = (folder / file).read_bytes()
        require(digest(data) == expected, f"{name} release differs at {file}")
        return data

    initial = read("init-generated-b/initialization.json", INITIAL)
    parameters = read("init-generated-b/parameters.f32le", PARAMETERS)
    checkpoint = read(PRIOR_INPUTS[name] + ".json", PRIOR_INPUTS[name])
    result = derive(initial, parameters, checkpoint)
    require(result["initialization_sha256"] == TARGET_INITIAL
            and result["checkpoint_sha256"] == REBOUND[name], f"{name} reconstruction differs")
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for name in OPPONENTS:
        parser.add_argument("--" + name, required=True, type=Path, help="local release weights directory")
    args = parser.parse_args(argv)
    try:
        registry = (ROOT / "data/cards_v1.json").read_bytes()
        require(digest(registry) == CARDS_SHA and len(json.loads(registry)["cards"]) == 192,
                "local card registry differs")
        print(canonical({"target_card_db": TARGET_DB,
                         "opponents": {name: verify(name, getattr(args, name)) for name in OPPONENTS}}))
    except (KeyError, OSError, TypeError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
