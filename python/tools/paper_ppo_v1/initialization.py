"""Regenerate a fresh start in a separate CPU process, without any games."""

import argparse
from hashlib import sha256

from mtg_kernel_rl import determinism, features_v7, phase1_fresh_initialization_v1 as fresh
from paper_ppo_bindings_v1 import TARGET_DB
from paper_ppo_episodes_v1 import reproduce_seeded_net8
from paper_paired_ppo_v1 import ARMS, CARDS_SHA, ROOT, TRAINING_SEEDS, canonical, require
from .models import Learner


def regenerate(arm, seed):
    require(type(seed) is int and seed in TRAINING_SEEDS and arm in ARMS, "unknown fresh model")
    determinism.configure_torch_determinism()
    if arm == "entities":
        return Learner(arm, seed, "cpu").start["initial_parameters_sha256"]

    def source(i):
        return sha256((ROOT / fresh.SOURCE_PATHS_V4[i]).read_bytes()).hexdigest()

    target = dict(registry=dict(path=str(ROOT / fresh.SOURCE_PATHS_V4[7]), sha256=CARDS_SHA),
                  card_db_hash=TARGET_DB, feature_contract_digest=features_v7.feature_contract_fingerprint(),
                  feature_encoding_digest=features_v7.encoding_contract_fingerprint(),
                  features_source_sha256=source(5), feature_descriptor_sha256=source(6))
    request = dict(schema=fresh.REQUEST_SCHEMA, lineage_id=f"paper-net8-{seed}", base_seed=seed, target=target)
    manifest, payload = fresh.generate_initialization_v1(request)
    return reproduce_seeded_net8(seed, request, manifest, payload)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("arm", choices=ARMS)
    parser.add_argument("seed", type=int)
    args = parser.parse_args()
    print(canonical(dict(arm=args.arm, training_seed=args.seed, parameters=regenerate(args.arm, args.seed))))
