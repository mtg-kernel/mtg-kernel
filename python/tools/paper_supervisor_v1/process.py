"""Bound the whole worker tree, including the trainer and regeneration process."""

from contextlib import contextmanager
import ctypes as ct
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
from uuid import uuid4

from paper_paired_ppo_v1 import ROOT, canonical, require


def _windows_job(proc, name):
    from ctypes import wintypes as wt

    dll = ct.WinDLL("kernel32", use_last_error=True)
    handle = wt.HANDLE
    dll.CreateJobObjectW.argtypes = (wt.LPVOID, wt.LPCWSTR)
    dll.CreateJobObjectW.restype = handle
    dll.SetInformationJobObject.argtypes = (handle, ct.c_int, wt.LPVOID, wt.DWORD)
    dll.AssignProcessToJobObject.argtypes = (handle, handle)
    dll.CloseHandle.argtypes = (handle,)

    class Basic(ct.Structure):
        _fields_ = [("process_time", ct.c_longlong), ("job_time", ct.c_longlong), ("flags", wt.DWORD),
                    ("min", ct.c_size_t), ("max", ct.c_size_t), ("active", wt.DWORD),
                    ("affinity", ct.c_size_t), ("priority", wt.DWORD), ("scheduling", wt.DWORD)]

    class Extended(ct.Structure):
        _fields_ = [("basic", Basic), ("io", ct.c_ulonglong * 6), ("limits", ct.c_size_t * 4)]

    job = dll.CreateJobObjectW(None, name)
    if not job:
        raise ct.WinError(ct.get_last_error())
    limits = Extended()
    limits.basic.flags = 0x2000  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    if (not dll.SetInformationJobObject(job, 9, ct.byref(limits), ct.sizeof(limits))
            or not dll.AssignProcessToJobObject(job, int(proc._handle))):
        error = ct.get_last_error()
        dll.CloseHandle(job)
        raise ct.WinError(error)
    return lambda: dll.CloseHandle(job)


def verify_containment():
    """A Windows venv launcher can create its Python child before assignment."""
    if os.name != "nt":
        return
    from ctypes import wintypes as wt

    dll = ct.WinDLL("kernel32", use_last_error=True)
    dll.OpenJobObjectW.argtypes = (wt.DWORD, wt.BOOL, wt.LPCWSTR)
    dll.OpenJobObjectW.restype = wt.HANDLE
    dll.IsProcessInJob.argtypes = (wt.HANDLE, wt.HANDLE, ct.POINTER(wt.BOOL))
    dll.CloseHandle.argtypes = (wt.HANDLE,)
    job = dll.OpenJobObjectW(4, False, os.environ["PAPER_JOB_NAME"])  # JOB_OBJECT_QUERY
    if not job:
        raise ct.WinError(ct.get_last_error())
    try:
        member = wt.BOOL()
        if not dll.IsProcessInJob(wt.HANDLE(-1), job, ct.byref(member)):
            raise ct.WinError(ct.get_last_error())
        require(member.value, "worker escaped its Windows job")
    finally:
        dll.CloseHandle(job)


def _posix_guard(group):
    # A separate process can still kill the worker's entire session on
    # unexpected EOF, even if the supervisor itself died via SIGKILL.
    script = """import os, signal, sys
signal.signal(signal.SIGHUP, signal.SIG_IGN)
signal.signal(signal.SIGINT, signal.SIG_IGN)
print('ready', flush=True)
if not sys.stdin.buffer.read(1):
    try:
        os.killpg(int(sys.argv[1]), signal.SIGKILL)
    except ProcessLookupError:
        pass
"""
    watcher = subprocess.Popen([sys.executable, "-I", "-B", "-c", script, str(group)],
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, start_new_session=True)
    with watcher.stdout:
        require(watcher.stdout.readline() == b"ready\n", "no process group guard")
    return watcher


@contextmanager
def contained(command, **kwargs):
    """Child must wait for stdin before spawning any descendants."""
    windows = os.name == "nt"
    if windows:
        name = "Local\\kernel-ppo-" + uuid4().hex
        kwargs["env"] = dict(kwargs.get("env") or os.environ, PAPER_JOB_NAME=name)
    proc = subprocess.Popen(command, stdin=subprocess.PIPE, start_new_session=not windows,
                            creationflags=subprocess.BELOW_NORMAL_PRIORITY_CLASS if windows else 0, **kwargs)
    close = watcher = None
    try:
        if windows:
            close = _windows_job(proc, name)
        else:
            watcher = _posix_guard(proc.pid)
        yield proc
    finally:
        if close:
            close()
        if not windows:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        if proc.poll() is None:
            proc.kill()
        proc.wait(timeout=15)
        proc.stdin.close()
        if watcher:
            try:
                watcher.stdin.write(b"1")
                watcher.stdin.close()
            finally:
                require(watcher.wait(timeout=5) == 0, "process group guard failed")


def check_incident(path, request, directory):
    """The operator must interrupt an active study block before publication."""
    import json
    from .common import endpoint
    from .study import EnvironmentalVoid

    if not path.exists():
        return
    row = json.loads(path.read_bytes())
    job = request["job"]
    require(request["manifest"]["scope"] == "study" and job["op"] == "block"
            and row["operator"] == request["manifest"]["operator"]
            and row["allocation_sha256"] == request["identity"]
            and row["job"] == [job["ordinal"], job["attempt"], job["block"]]
            and not endpoint(directory, job, job["block"]).exists(), "invalid environmental interruption")
    raise EnvironmentalVoid(row["incident"])


def invoke(directory, label, request, deadline, guard):
    """Use files for both directions so a full pipe cannot prevent a timeout."""
    import json

    python = ROOT / "python"
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(map(str, (python, python / "tools"))),
               PYTHONNOUSERSITE="1", PYTHONHASHSEED="0", CUBLAS_WORKSPACE_CONFIG=":4096:8",
               OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1",
               NVIDIA_TF32_OVERRIDE="0", CUDA_DEVICE_ORDER="PCI_BUS_ID")
    if "cuda_allocator_mib" in request["manifest"]:
        # Set this before the worker imports Torch. Ragged graphs produce many
        # similar allocation sizes, otherwise cached separately until pressure.
        env.pop("PYTORCH_ALLOC_CONF", None)
        env["PYTORCH_CUDA_ALLOC_CONF"] = ("backend:native,roundup_power2_divisions:4,"
                                           "garbage_collection_threshold:0.7")
    directory = Path(directory)
    command = [sys.executable, "-B", "-P", "-m", "paper_supervisor_v1.worker"]
    incident = directory / (label + ".void.json")
    require(not os.path.lexists(incident), "pre-existing interruption")
    guard()
    with tempfile.TemporaryDirectory(dir=directory) as tmp, (directory / (label + ".log")).open("xb") as log:
        path = Path(tmp) / "request.json"
        path.write_bytes(canonical(request).encode())
        with contained([*command, str(path)], stdout=log, stderr=log, cwd=directory, env=env) as proc:
            require(time.monotonic_ns() < deadline, "job expired before start")
            proc.stdin.write(b"1")
            proc.stdin.close()
            while True:
                remaining = (deadline - time.monotonic_ns()) / 1e9
                if remaining <= 0:
                    raise TimeoutError("job deadline exceeded")
                try:
                    code = proc.wait(timeout=min(remaining, 2.0))
                except subprocess.TimeoutExpired:
                    guard()
                    if proc.poll() is None:
                        check_incident(incident, request, directory)
                else:
                    break
        require(code == 0, f"{label} worker failed ({code}), see private log")
        require(not os.path.lexists(incident), "late interruption")
        result = json.loads((Path(tmp) / "answer.json").read_bytes())
        guard()
        if time.monotonic_ns() > deadline:
            raise TimeoutError("job deadline exceeded")
        return result
