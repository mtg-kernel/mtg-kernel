"""The Rust exports the FlatV9 parity tests read, each named by an
environment variable.

Where an export is not set, its tests skip, except under
``MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS=1`` (CI's FlatV9 parity step, which writes
every export first): there a missing export fails, and the coverage path must
hold the fixtures' own export, so CI cannot pass these checks by skipping
them. A recorded-state export still replays standalone without it.
"""
from __future__ import annotations

import os
import unittest

REQUIRE_EXPORTS = "MTG_KERNEL_FLAT_V9_REQUIRE_EXPORTS"


def exports_required() -> bool:
    """Whether every export is required (CI's FlatV9 parity steps)."""
    return os.environ.get(REQUIRE_EXPORTS) == "1"


def optional_export(variable: str) -> str | None:
    """The export's path, or None when it is not set and not required."""
    path = os.environ.get(variable)
    if path:
        return path
    if exports_required():
        raise AssertionError(f"{variable} is not set, and {REQUIRE_EXPORTS}=1 requires it")
    return None


def export_path(variable: str) -> str:
    """The export's path; a test without it skips unless it is required."""
    path = optional_export(variable)
    if path is None:
        raise unittest.SkipTest(f"{variable} is not set")
    return path


def tensor_bits(tensor) -> tuple:
    """Include the layout even for empty tensors and equal-width dtypes."""
    return tensor.dtype, tuple(tensor.shape), tensor.numpy().tobytes()


def native_arrays(case: dict) -> dict:
    """Read the native layout without consulting the Python encoder.

    The widths follow native_flat_tensorizer_v9::schema_v9. Use the
    native token and index vectors to count records, and the actual menu
    to count actions. An empty pairing still has two columns.
    """
    from math import prod

    import torch

    raw = case["tensor"]
    objects = len(raw["object_card_ids"])
    edges = len(raw["edge_source_indices"])
    refs = len(raw["action_ref_card_ids"])
    pairs = len(raw["pairing_node_indices"]) // 2
    layout = {
        "state": (torch.float32, (290,)),
        "object_features": (torch.float32, (objects, 131)),
        "object_card_ids": (torch.int64, (objects,)),
        "object_groups": (torch.int64, (objects,)),
        "object_node_ids": (torch.int64, (objects,)),
        "edge_features": (torch.float32, (edges, 41)),
        "edge_source_indices": (torch.int64, (edges,)),
        "edge_target_indices": (torch.int64, (edges,)),
        "action_features": (torch.float32, (len(case["legal_actions"]), 196)),
        "action_ref_features": (torch.float32, (refs, 25)),
        "action_ref_card_ids": (torch.int64, (refs,)),
        "action_ref_action_indices": (torch.int64, (refs,)),
        "action_ref_node_indices": (torch.int64, (refs,)),
        "pairing_node_indices": (torch.int64, (pairs, 2)),
    }
    if raw.keys() != layout.keys():
        raise AssertionError(f"unexpected tensor names {sorted(raw.keys() ^ layout.keys())}")
    result = {}
    for name, values in raw.items():
        dtype, shape = layout[name]
        if not isinstance(values, list):
            raise AssertionError(f"{name} expected a flat native array")
        if len(values) != prod(shape):
            raise AssertionError(f"{name} expected {prod(shape)} native values, got {len(values)}")
        allowed = (int,) if dtype == torch.int64 else (int, float)
        if any(type(value) not in allowed for value in values):
            raise AssertionError(f"{name} expected flat numeric values for {dtype}")
        result[name] = torch.tensor(values, dtype=dtype).reshape(shape)
    return result


def native_tensors(case: dict, encoded) -> dict:
    """Require the Python layout to agree, including empty rows."""
    result = native_arrays(case)
    for name, tensor in result.items():
        dtype, shape = tensor.dtype, tuple(tensor.shape)
        actual = getattr(encoded, name)
        if actual.dtype != dtype or tuple(actual.shape) != shape:
            raise AssertionError(
                f"{name} expected {dtype} {shape}, got {actual.dtype} {tuple(actual.shape)}"
            )
    return result
