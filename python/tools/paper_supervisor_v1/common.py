"""Bindings shared by the parent and its single-use workers."""

from hashlib import sha256
from pathlib import Path

from paper_paired_ppo_v1 import canonical

WIDTHS = (1, 16, 64, 128, 256)


def digest(value):
    return sha256(canonical(value).encode()).hexdigest()


def supervisor_digest():
    return digest({p.name: sha256(p.read_bytes()).hexdigest() for p in Path(__file__).parent.glob("*.py")})


def endpoint(directory, job, block):
    return directory / f"run-{job['ordinal']:02}-{job['attempt']}-{block:02}.rl06"
