"""Run a preflight or a separately authorized, manifest-bound paper job."""

import argparse
from hashlib import sha256
from pathlib import Path
import time
from uuid import uuid4

from .control import Controller, load_manifest, publish


def main(argv=None):
    start = time.monotonic_ns()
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
    path = Path(manifest["output"])
    action = dict(mode=opts.mode, manifest_sha256=opts.sha256, started_unix_ns=time.time_ns())
    charge = "charge-" + uuid4().hex + ".json"
    try:
        controller = Controller(manifest, opts.sha256, probing, start=start)
        if probing:
            answer = "probe_sha256", controller.probe()
        else:
            result = controller.launch(opts.probe_sha256)
            answer = result["status"], result["manifest_sha256"]
        action.update(status="complete", result_sha256=answer[1])
    except BaseException as exc:
        action.update(status="stopped", reason=type(exc).__name__)
        raise
    finally:
        local = path / "manifest.json"
        if local.is_file() and sha256(local.read_bytes()).hexdigest() == opts.sha256:
            elapsed = (time.monotonic_ns() - start + 999_999) // 1_000_000
            publish(path / charge, dict(action, elapsed_ms=elapsed))
    print(*answer)


if __name__ == "__main__":
    main()
