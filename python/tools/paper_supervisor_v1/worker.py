"""A one-command CUDA process. Wait for the parent's containment handshake."""

import json
import os
from pathlib import Path
import platform
import sys
import time

from .common import WIDTHS, endpoint, supervisor_digest


def configure_allocator(cuda, device, limit_mib):
    """Limit the worker's caching allocator, including the optimizer and replay."""
    backend = cuda.get_allocator_backend()
    if limit_mib is not None:
        total = cuda.get_device_properties(device).total_memory
        cap = limit_mib << 20
        if backend != "native" or not 0 < cap <= total:
            raise ValueError("unsupported CUDA allocator or budget")
        cuda.set_per_process_memory_fraction(cap / total, device)
    return dict(backend=backend, limit_mib=limit_mib,
                config=os.getenv("PYTORCH_ALLOC_CONF") or os.getenv("PYTORCH_CUDA_ALLOC_CONF"))


def execute(request, directory):
    import numpy as np
    import torch

    import paper_paired_ppo_v1 as study
    from mtg_kernel_rl.determinism import configure_torch_determinism
    from paper_ppo_v1 import store, trainer
    from paper_paired_ppo_v1 import require
    from .probe import measure

    manifest = request["manifest"]
    device = manifest["device"]
    job = request["job"]
    configure_torch_determinism()
    torch.set_float32_matmul_precision("highest")
    torch.backends.cuda.enable_flash_sdp(False)
    torch.backends.cuda.enable_mem_efficient_sdp(False)
    torch.backends.cuda.enable_cudnn_sdp(False)
    torch.backends.cuda.enable_math_sdp(True)
    torch.backends.cuda.matmul.allow_tf32 = False
    torch.backends.cudnn.allow_tf32 = False
    torch.backends.cudnn.benchmark = False
    torch.cuda.set_device(device)
    allocator = configure_allocator(torch.cuda, device, manifest.get("cuda_allocator_mib"))
    actual = getattr(torch.cuda.get_device_properties(device), "uuid", None)
    if actual is None:
        require(torch.cuda.device_count() == 1, "cannot verify CUDA ordinal")
    else:
        require(str(actual).lower().removeprefix("gpu-") == request["gpu_uuid"].lower().removeprefix("gpu-"),
                "CUDA device differs from monitored GPU")
    require(os.environ["CUBLAS_WORKSPACE_CONFIG"] == ":4096:8", "CUDA workspace not pinned")

    def identity():
        return dict(torch=str(torch.__version__), python=platform.python_version(), numpy=np.__version__,
                    cuda=torch.version.cuda, gpu=torch.cuda.get_device_name(device),
                    capability=list(torch.cuda.get_device_capability(device)), supervisor=supervisor_digest(),
                    allocator=allocator,
                    deterministic=torch.are_deterministic_algorithms_enabled(),
                    warn_only=torch.is_deterministic_algorithms_warn_only_enabled(),
                    workspace=os.environ["CUBLAS_WORKSPACE_CONFIG"], attention="math",
                    intra=torch.get_num_threads(), inter=torch.get_num_interop_threads(),
                    tf32=torch.backends.cuda.matmul.allow_tf32, precision=torch.get_float32_matmul_precision(),
                    trainer=trainer._code_identity(), binary=store.file_digest(manifest["binary"]))

    observed = identity()
    require(observed["binary"] == manifest["binary_sha256"], "binary changed")
    if job["op"] == "probe":
        starts, measurements = [], []
        seeds = study.TRAINING_SEEDS if manifest["scope"] == "study" else study.TRAINING_SEEDS[:1]
        for i, seed in enumerate(seeds):
            for arm in (study.ARMS[::-1] if i % 2 else study.ARMS):
                print("regenerating", i, arm, flush=True)
                starts.append(trainer.checked_start(arm, seed, device))
        for start in starts[:2]:
            print("measuring", start["arm"], flush=True)
            measurements.append(measure(manifest, start, directory, WIDTHS))
        result = dict(starts=starts, measurements=measurements)
    else:
        require(observed == request["runtime"], "runtime changed from probe")
        run = trainer.Run(store.Pin(Path(manifest["binary"]), observed["binary"]), request["identity"],
                          request["start"], request["width"], device, manifest["tensor_bytes"])
        result = run_one(run, job, manifest, directory)
    torch.cuda.synchronize(device)
    require(observed == identity(), "runtime changed during job")
    return dict(runtime=observed, result=result, peak_allocated=torch.cuda.max_memory_allocated(device),
                peak_reserved=torch.cuda.max_memory_reserved(device))


def run_one(run, job, manifest, directory):
    from paper_ppo_v1 import store
    from paper_paired_ppo_v1 import require

    number = job["block"]

    def pin(index, key):
        if index <= 0:
            require(job[key] is None, "unexpected initial checkpoint")
            return None
        return store.Pin(endpoint(directory, job, index), job[key])

    if job["op"] == "development":
        require(manifest["scope"] == "study", "no panel during qualification")
        name = job["opponent"]
        return run.development(number, pin(number, "checkpoint"), name, manifest["opponents"][name],
                               manifest["study"]["opponent_sha256"][name], job["seat"])

    require(job["op"] in ("block", "replay"), "invalid training operation")
    replay = job["op"] == "replay"
    phases = {}
    retained = [0]

    def progress(phase, **fields):
        if "retained" in fields:
            retained[0] = max(retained[0], fields["retained"])
        phases.setdefault(phase, time.monotonic_ns())
        if "cuda_allocator_mib" in manifest:
            import torch
            fields.update(cuda_allocated=torch.cuda.memory_allocated(run.device),
                          cuda_reserved=torch.cuda.memory_reserved(run.device),
                          cuda_peak=torch.cuda.max_memory_allocated(run.device))
        print(time.time_ns(), phase, json.dumps(fields), flush=True)

    progress("setup")
    result = run.block(number, current=pin(number - 1, "current"), previous=pin(number - 2, "previous"),
                       g115=manifest["opponents"]["g115"], output=None if replay else endpoint(directory, job, number),
                       replay=pin(number, "checkpoint") if replay else None, progress=progress)
    progress("durable")
    if replay and manifest["scope"] == "qualify":
        # Exercise the real next-block load path without collecting another game.
        model, _, _ = run._load(run._identity(), number, pin(number, "checkpoint"))
        require(model.step == result["optimizer"]["adam_step"], "post-replay Adam step differs")
        check_restore(model)
    phases["done"] = time.monotonic_ns()
    return dict(publication=result, phases_ns={a: phases[b] - phases[a] for a, b in (
        ("setup", "collect"), ("collect", "update"), ("update", "publish"), ("publish", "durable"),
        ("durable", "done"))}, sampled_retained_bytes=retained[0])


def check_restore(model):
    import io
    import torch

    from paper_paired_ppo_v1 import require
    from paper_ppo_v1.models import MAGIC

    def same(a, b):
        if isinstance(a, torch.Tensor):
            return a.dtype == b.dtype and torch.equal(a.cpu(), b)
        if isinstance(a, dict):
            return a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
        if isinstance(a, (list, tuple)):
            return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b, strict=True))
        return a == b

    if model.arm == "net8":
        require(model._net8_image() == model.container, "net-8 restore differs")
    else:
        saved = torch.load(io.BytesIO(model.container[len(MAGIC):]), map_location="cpu", weights_only=True)
        require(same(model.entity.state_dict(), saved["net"]) and same(model.opt.state_dict(), saved["adam"]),
                "entity restore differs")


if __name__ == "__main__":
    if sys.stdin.buffer.read(1) != b"1":
        raise SystemExit("missing supervisor")
    from .process import verify_containment
    verify_containment()
    path = Path(sys.argv[1])
    answer = execute(json.loads(path.read_bytes()), path.parent.parent)
    with (path.parent / "answer.json").open("xb") as output:
        output.write(json.dumps(answer, allow_nan=False).encode())
