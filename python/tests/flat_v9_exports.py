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
