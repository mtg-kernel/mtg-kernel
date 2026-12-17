"""Run a preflight or a separately authorized, manifest-bound paper job."""

import argparse
from pathlib import Path

from .control import Controller, load_manifest


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("mode", choices=("probe", "qualify", "study"))
    cli.add_argument("manifest", type=Path)
    cli.add_argument("--sha256", required=True)
    cli.add_argument("--probe-sha256")
    opts = cli.parse_args(argv)
    manifest = load_manifest(opts.manifest, opts.sha256)
    probing = opts.mode == "probe"
    if probing == bool(opts.probe_sha256) or (not probing and opts.mode != manifest["scope"]):
        cli.error("scope mismatch or missing/unexpected probe digest")
    controller = Controller(manifest, opts.sha256, probing)
    if probing:
        print("probe_sha256", controller.probe())
    else:
        result = controller.launch(opts.probe_sha256)
        print(result["status"], result["manifest_sha256"])


if __name__ == "__main__":
    main()
