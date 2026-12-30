"""Private, immutable publications. A single file binds the native transcript,
optimizer, generators and model. The caller's ledger pins its entire digest.
"""

from dataclasses import dataclass
from hashlib import file_digest as hash_file, sha256
import json
import os
from pathlib import Path
import tempfile
from struct import unpack_from

from paper_paired_ppo_v1 import require, check_hash
from .protocol import framed

MAGIC = b"RL06V1\0\0"


def sha(data):
    return sha256(data).hexdigest()


def file_digest(path):
    with open(path, "rb") as f:
        return hash_file(f, "sha256").hexdigest()


@dataclass(frozen=True)
class Pin:
    path: Path
    sha256: str

    def checked(self):
        check_hash(self.sha256)
        require(file_digest(self.path) == self.sha256, "pinned file changed")
        return self.path

    def read(self):
        data = Path(self.path).read_bytes()
        require(sha(data) == self.sha256, "published bytes changed")
        return data


def _sync_directory(directory):
    if os.name == "posix":
        fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


def publish(path, record, state):
    """Sole writer. A crash leaves either no publication or the complete file.

    A retry may recognize the same publication after a lost acknowledgement.
    Never replace a prior endpoint. Use a local filesystem with durable hard links.
    """
    path = Path(path)
    require(record["progress"]["state_sha256"] == sha(state), "unbound state")
    header = MAGIC + framed(record)
    digest = sha256(header)
    digest.update(state)
    pin = Pin(path, digest.hexdigest())
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".paper-", delete=False) as f:
        temp = Path(f.name)
        try:
            f.write(header)
            f.write(state)
            f.flush()
            os.fsync(f.fileno())
        except BaseException:
            f.close()
            temp.unlink(missing_ok=True)
            raise
    try:
        try:
            os.link(temp, path)
        except FileExistsError:
            pin.checked()
    finally:
        temp.unlink(missing_ok=True)
    _sync_directory(path.parent)
    return pin


def restore(pin):
    data = pin.read()
    require(data.startswith(MAGIC) and len(data) >= len(MAGIC) + 4, "wrong publication")
    size, = unpack_from("<I", data, len(MAGIC))
    start = len(MAGIC) + 4
    require(0 < size <= 16 << 20 and start + size < len(data), "invalid publication size")
    record = json.loads(data[start:start + size])
    state = data[start + size:]
    require(sha(state) == record["progress"]["state_sha256"], "wrong state bytes")
    return record, state
