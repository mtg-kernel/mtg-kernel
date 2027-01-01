"""Deal as deal.py does, but refuse a JSON input in which an object names a member twice.

deal.py decodes its inputs with the default JSON decoder, which keeps only the last of two equal
member names. A drafted deck file with two `mainboard` lists is then dealt from one of them, while
the recorded digest covers the whole file. This entry point refuses such a file before it deals or
writes anything. The names are compared after decoding, so an escaped spelling of the same name
counts, and every object of every input is checked, at any depth.

Usage: the arguments of deal.py, for both of its forms:
  deal_strict.py --pool POOL.json --constants CONSTANTS.json --namespace NS --run RUN
                 --update-start U0 --update-end U1 [--base BASE.json]
                 [--max-physical-decisions N] [--max-policy-steps N] [--out OUT.json]
  deal_strict.py --pool POOL.json --constants CONSTANTS.json --namespace NS --run RUN
                 --read-b-deck DECK.json --index I [--base BASE.json]
                 [--max-physical-decisions N] [--max-policy-steps N] [--out OUT.json]

deal.py is pinned by its sha256 and stays as it is. This file runs the code of deal.py in a module
of its own, where only the JSON decoder and this help text differ. Any other input gives the output
bytes, the recorded digests and the error messages that deal.py gives. Every message, those for
duplicate members and wrong arguments included, and the usage line name deal.py. A module that
imports `deal` is not affected.
"""

from __future__ import annotations

import argparse
from functools import partial
import importlib.util
import json
from pathlib import Path
from types import ModuleType, SimpleNamespace
from typing import Any

DEALER_PATH = Path(__file__).resolve().with_name("deal.py")


class DuplicateMemberError(ValueError):
    """An object of a JSON input names one member twice."""


def _unique_members(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    obj: dict[str, Any] = {}
    for key, value in pairs:
        if key in obj:
            raise DuplicateMemberError(f"duplicate JSON key {key!r}")
        obj[key] = value
    return obj


def _strict_loads(text: str) -> Any:
    return json.loads(text, object_pairs_hook=_unique_members)


def _load_strict_dealer() -> ModuleType:
    """A separate copy of the deal.py beside this file, with the strict decoder in its one JSON reader."""
    spec = importlib.util.spec_from_file_location("cube_v1_deal_strict_dealer", DEALER_PATH)
    assert spec is not None and spec.loader is not None
    dealer = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(dealer)

    # The three names of the json module that deal.py uses.
    dealer.json = SimpleNamespace(loads=_strict_loads, dumps=json.dumps, JSONDecodeError=json.JSONDecodeError)
    read = dealer._read_json_with_sha256

    def read_naming_the_file(path: Path) -> tuple[Any, str]:
        try:
            return read(path)
        except DuplicateMemberError as exc:
            raise DuplicateMemberError(f"failed to parse JSON {path}: {exc}") from exc

    dealer._read_json_with_sha256 = read_naming_the_file

    # argparse would name this file in its usage and error lines. These are the two names deal.py uses.
    dealer.argparse = SimpleNamespace(
        ArgumentParser=partial(argparse.ArgumentParser, prog=DEALER_PATH.name),
        RawDescriptionHelpFormatter=argparse.RawDescriptionHelpFormatter,
    )
    dealer.__doc__ = __doc__  # the text of --help
    return dealer


_dealer = _load_strict_dealer()

build_schedule_from_paths = _dealer.build_schedule_from_paths
build_read_b_from_paths = _dealer.build_read_b_from_paths
main = _dealer.main


if __name__ == "__main__":
    raise SystemExit(main())
