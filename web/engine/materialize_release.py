"""Install the pinned browser engine assets for Pages."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ENGINE = Path(__file__).resolve().parent
ASSET_NAMES = {"engine.wasm.gz", "basilisk-3.bin", "basilisk-3.manifest.json"}


def materialize(assets, dist, pins):
    for pin in pins:
        name = pin["name"]
        src = assets / name
        if src.stat().st_size != pin["bytes"]:
            raise SystemExit(f"{name}: byte count differs from release.json")
        with src.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != pin["sha256"]:
                raise SystemExit(f"{name}: SHA-256 differs from release.json")

    dist.mkdir(parents=True, exist_ok=True)
    for pin in pins:
        name = pin["name"]
        shutil.copyfile(assets / name, dist / name)
    for name in ("engine.js", "worker.js"):
        shutil.copyfile(ENGINE / name, dist / name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--assets", type=Path, help="verify a local copy of the release files")
    parser.add_argument("--dist", type=Path, default=ENGINE / "dist")
    args = parser.parse_args()

    release = json.loads((ENGINE / "release.json").read_bytes())
    pins = release["assets"]
    if len(pins) != len(ASSET_NAMES) or {pin["name"] for pin in pins} != ASSET_NAMES:
        raise SystemExit("release.json must pin each engine asset exactly once")
    if args.assets:
        materialize(args.assets, args.dist, pins)
    else:
        with tempfile.TemporaryDirectory(prefix="live-engine-release-") as temp:
            command = [
                "gh", "release", "download", release["tag"],
                "--repo", "mtg-kernel/mtg-kernel", "--dir", temp,
            ]
            for pin in pins:
                command.extend(["--pattern", pin["name"]])
            subprocess.run(command, check=True)
            materialize(Path(temp), args.dist, pins)


if __name__ == "__main__":
    main()

