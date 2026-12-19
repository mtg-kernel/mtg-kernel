"""Build the interactive WASI reactor and derive its model from the public player."""
from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import shlex
import struct
import subprocess
import tempfile
import urllib.request
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGET = "wasm32-wasip1"
VERSION = "play-v1.2.1"
ARCHIVE = "Basilisk-Windows-x64.zip"
URL = f"https://github.com/jackmaiorino/spellbench/releases/download/{VERSION}/{ARCHIVE}"
ZIP_SHA = "b674ea125a00698335fcd7ffbee89e206febd73ab9d01ab538f18ab4870948fa"
ZIP_BYTES = 80_718_561
CHECKPOINT = "a7dd5e070f710bb2d217b96b1ce6d1c83526b42ed8742f00473bfcb61cdd7f1c"
BOT_SHA = "9afbb26ba74bf1c4ec61e9fd215b75ee236c33faaad27bd39cb6f34f13ab3387"
RUNTIME = "Basilisk-Windows-x64/runtime/"
DECKS = ("Affinity", "Burn", "CawGates", "Faeries", "Rally", "Spy")


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def download(destination: Path) -> None:
    with urllib.request.urlopen(URL, timeout=90) as response, destination.open("xb") as output:
        while chunk := response.read(1024 * 1024):
            if output.tell() + len(chunk) > ZIP_BYTES:
                raise ValueError("Unexpected player download size")
            output.write(chunk)


def extract(archive: Path) -> tuple[bytes, bytes]:
    # Never unpack or execute the desktop runtime. Read only the published
    # inference checkpoint, deck lists and card text after verifying the archive.
    with archive.open("rb") as src:
        if archive.stat().st_size != ZIP_BYTES or hashlib.file_digest(src, "sha256").hexdigest() != ZIP_SHA:
            raise ValueError("Wrong Spellbench player archive")
        with zipfile.ZipFile(src) as player:
            raw = player.read(f"{RUNTIME}weights/{CHECKPOINT}.json")
            catalog = f"{RUNTIME}python/spellbench/human/manabrew/"
            card_data = json.loads(player.read(catalog + "cards.json"))
            published = json.loads(player.read(catalog + "pauper_decks.json"))["decks"]
    if sha(raw) != CHECKPOINT:
        raise ValueError("Wrong Basilisk 4 checkpoint")
    parameters = json.loads(raw)["parameters"]
    registry = json.loads((ROOT / "data/cards_v1.json").read_bytes())["cards"]
    if len(registry) != 192:
        raise ValueError("The model needs the frozen Pauper registry")
    # Use the spectator export format. Keep the padding row and one row for
    # every registered card, including tokens. Other tensors remain exact.
    lean = bytearray()
    for tensor in parameters:
        values = tensor["values"]
        if tensor["name"] == "card_embedding.weight":
            values = values[: (len(registry) + 1) * 16]
        lean.extend(struct.pack(f"<{len(values)}I", *values))
    if sha(lean) != BOT_SHA:
        raise ValueError("Compact Basilisk 4 weights differ from the approved release")
    pool = json.loads((ROOT / "data/pauper_pool_v1.json").read_bytes())["decks"]
    decks = {row["id"]: row["mainboard"]["cards"] for row in pool if row["id"] in DECKS}
    if set(decks) != set(DECKS) or any(sum(c["count"] for c in cards) != 60 for cards in decks.values()):
        raise ValueError("Missing or incomplete deck")
    for name, cards in decks.items():
        # Spellbench lists both faces for the single transforming Saga.
        released = [
            {"name": card["name"].removesuffix(" // Vector Glider"), "count": card["count"]}
            for card in published[name]
        ]
        if cards != released:
            raise ValueError(f"{name} differs from the public Basilisk 4 player")
        for card in cards:
            if card["name"] not in card_data:
                raise ValueError(f'Missing card text for {card["name"]}')
    return bytes(lean), json.dumps({"cards": card_data, "decks": decks}, sort_keys=True).encode()


def compile_wasm() -> Path:
    target = Path(os.environ.get("CARGO_TARGET_DIR", HERE / "target")).resolve()
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    flags = os.environ.get("CARGO_ENCODED_RUSTFLAGS")
    options = flags.split("\x1f") if flags else shlex.split(os.environ.get("RUSTFLAGS", ""))
    for root, substitute in ((cargo, "/cargo"), (target, "/target"), (ROOT, "/workspace")):
        for spelling in dict.fromkeys([str(root), root.as_posix()]):
            options.append(f"--remap-path-prefix={spelling}={substitute}")
    options.extend(["-C", "link-arg=-zstack-size=8388608"])
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_ENCODED_RUSTFLAGS="\x1f".join(options))
    subprocess.run(["cargo", "build", "--locked", "--release", "--lib", "--target", TARGET,
                    "-j", str(min(4, int(os.environ.get("CARGO_BUILD_JOBS", "2"))))],
                   cwd=HERE, env=env, check=True)
    return target / TARGET / "release" / "mtgk_play.wasm"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--archive", type=Path, help="local copy of the public Windows release")
    parser.add_argument("--wasm", type=Path, help="already compiled mtgk_play.wasm from this source tree")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="basilisk-play-") as tmp:
        archive = args.archive or Path(tmp) / ARCHIVE
        if not args.archive:
            download(archive)
        weights, cards = extract(archive)
    wasm = (args.wasm or compile_wasm()).read_bytes()
    if not wasm.startswith(b"\0asm\x01\0\0\0"):
        raise ValueError("Expected a WebAssembly module")
    manifest = {
        "schema": 1, "bot": "Basilisk 4", "release": VERSION,
        "wasm": {"bytes": len(wasm), "sha256": sha(wasm)},
        "weights": {"bytes": len(weights), "sha256": sha(weights)},
        "cards": {"bytes": len(cards), "sha256": sha(cards)},
    }
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "basilisk-4.bin").write_bytes(weights)
    (args.out / "cards.json").write_bytes(cards)
    (args.out / "play.wasm.gz").write_bytes(gzip.compress(wasm, compresslevel=9, mtime=0))
    (args.out / "assets.json").write_bytes(json.dumps(manifest, indent=2).encode() + b"\n")
    print(json.dumps(manifest))


if __name__ == "__main__":
    main()
