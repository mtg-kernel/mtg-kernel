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
    if dist.is_symlink() or (dist.exists() and not dist.is_dir()):
        raise SystemExit(f"{dist}: expected a real directory")
    dist = dist.resolve()
    if dist == dist.parent or dist == ENGINE or dist in ENGINE.parents:
        raise SystemExit(f"{dist}: refusing to replace a root or engine source directory")
    dist.parent.mkdir(parents=True, exist_ok=True)

    work = Path(tempfile.mkdtemp(prefix=f".{dist.name}-", dir=dist.parent)).resolve()
    assert work.parent == dist.parent
    staged = work / "staged"
    previous = work / "previous"
    installed = False
    try:
        staged.mkdir()
        for pin in pins:
            name = pin["name"]
            asset = staged / name
            shutil.copyfile(assets / name, asset)
            if asset.stat().st_size != pin["bytes"]:
                raise SystemExit(f"{name}: byte count differs from release.json")
            with asset.open("rb") as stream:
                if hashlib.file_digest(stream, "sha256").hexdigest() != pin["sha256"]:
                    raise SystemExit(f"{name}: SHA-256 differs from release.json")
        for name in ("engine.js", "worker.js"):
            shutil.copyfile(ENGINE / name, staged / name)

        # Portable directory replacement uses two renames on the same filesystem.
        if dist.exists():
            dist.replace(previous)
        try:
            staged.replace(dist)
            installed = True
        except BaseException:
            if previous.exists():
                previous.replace(dist)
            raise
    finally:
        # Keep the backup if restoring it failed.
        if installed or not previous.exists():
            shutil.rmtree(work)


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

