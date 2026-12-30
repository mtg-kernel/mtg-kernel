"""Materialize an engineering-only by-name census from a pinned standalone pair deal.

The caller supplies the independent hash of deal.py's original file and keeps
that file. Pin the returned bytes separately before handing either to a runner.
Nothing here authorizes a baseline, runs a game or changes a recorded schedule.
"""

from __future__ import annotations

import hashlib
import json

from . import deal


def _unique(items: list[tuple[str, object]]) -> dict:
    result = dict(items)
    if len(items) != len(result):
        raise ValueError("duplicate JSON key in census input")
    return result


def _reject_constant(value: str) -> None:
    raise ValueError(f"non-finite JSON constant in census input: {value}")


def _load(data: bytes) -> dict:
    return json.loads(data.decode("utf-8"), object_pairs_hook=_unique, parse_constant=_reject_constant)


def materialize(
    *,
    pool: bytes,
    constants: bytes,
    namespace: str,
    run: str,
    update_start: int,
    update_end: int,
    dealer_sha256: str,
) -> bytes:
    """Require the same pool, constants, order, seeds and caps as the original deal."""
    if type(update_end) is not int or update_end > (1 << 64) - 1:
        raise ValueError("expected an unsigned 64-bit census update endpoint")
    doc = deal.build_schedule(
        _load(pool),
        _load(constants),
        namespace,
        run,
        update_start,
        update_end,
        pool_sha256=hashlib.sha256(pool).hexdigest(),
        constants_sha256=hashlib.sha256(constants).hexdigest(),
        max_physical_decisions=16_384,
        max_policy_steps=32_768,
    )
    if doc["schema"] != "cube_deal_schedule/v1" or doc["constants"]["deck_size"] != 40:
        raise ValueError("expected a standalone 40-card pair schedule")
    original = deal.serialize_json(doc).encode("utf-8")
    if hashlib.sha256(original).hexdigest() != dealer_sha256:
        raise ValueError("the regenerated schedule differs from the independent dealer pin")
    del original

    # Preserve the dealer's field order. The native reader reconstructs and
    # hashes its exact indented v1 bytes as well as the compact v2 bytes.
    doc["schema"] = "cube_deal_schedule/v2"
    doc["cube_hand_profile"] = "cube-hand/v2"
    doc["hand_knowledge_by_name_v2"] = True
    for iteration in doc["iterations"]:
        for entry in iteration["episodes"]:
            entry["episode"]["hand_knowledge_by_name_v2"] = True
    compact = json.dumps(doc, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return (compact + "\n").encode("utf-8")
