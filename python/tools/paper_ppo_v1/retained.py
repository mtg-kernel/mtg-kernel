"""Private learner rows. Bound retained payload plus one live learner batch."""

from dataclasses import dataclass
from struct import Struct
import zlib

import numpy as np

from paper_paired_ppo_v1 import require
from .net8 import WIDTHS
from .protocol import FLOATS, GRAPH, INTS

_FLAT = FLOATS + INTS
_LAYOUT = {keys: Struct("<" + "I" * len(keys)) for keys in (GRAPH, _FLAT)}


def _dtype(key):
    return "<i4" if key in GRAPH else "<f4" if key in FLOATS else "<i8"


@dataclass(slots=True)
class Store:
    limit: int
    retained: int = 0
    raw: int = 0
    peak: int = 0

    def check(self, live):
        self.peak = max(self.peak, self.retained + live)
        require(self.peak <= self.limit, "learner tensor byte limit exceeded")

    def keep(self, state):
        # Only the already validated, canonical learner view is serialized.
        # Never keep the entire native packet or the opponent's other rows.
        head = state.get("head")
        keys = GRAPH if head is not None else _FLAT
        arrays = [np.ascontiguousarray(state[k], _dtype(k)).reshape(-1) for k in keys]
        lengths = _LAYOUT[keys].pack(*(a.size for a in arrays))
        raw = b"".join([lengths, *[memoryview(a).cast("B") if a.size else b"" for a in arrays]])
        self.check(len(raw))
        payload = zlib.compress(raw, level=1)
        self.raw += len(raw)
        self.retained += len(payload)
        self.check(len(raw))
        return Packed(self, head, len(raw), payload)


@dataclass(frozen=True, slots=True)
class Packed:
    store: Store
    head: int | None
    size: int
    data: bytes

    def unpack(self):
        raw = zlib.decompress(self.data)
        require(len(raw) == self.size, "truncated learner row")
        keys = GRAPH if self.head is not None else _FLAT
        layout = _LAYOUT[keys]
        offset = layout.size
        row = {} if self.head is None else {"head": self.head}
        for key, n in zip(keys, layout.unpack_from(raw), strict=True):
            a = np.frombuffer(raw, dtype=_dtype(key), count=n, offset=offset)
            offset += a.nbytes
            row[key] = a.reshape(-1, WIDTHS[key]) if key in FLOATS else a
        require(offset == self.size, "unexpected learner bytes")
        return row


def materialize(batch):
    """Expand only one vocabulary chunk or complete PPO minibatch, in order."""
    if not batch or not isinstance(batch[0], Packed):
        return batch
    store = batch[0].store
    require(all(p.store is store for p in batch), "different learner blocks")
    store.check(sum(p.size for p in batch))
    return [p.unpack() for p in batch]
