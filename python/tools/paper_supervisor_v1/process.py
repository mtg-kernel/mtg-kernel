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

from paper_paired_ppo_v1 import ROOT, canonical, require


def _windows_job(proc):
    from ctypes import wintypes as wt

    dll = ct.WinDLL("kernel32", use_last_error=True)
    handle = wt.HANDLE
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

    job = dll.CreateJobObjectW(None, None)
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


@contextmanager
def contained(command, **kwargs):
    """Child must wait for stdin before spawning any descendants."""
    windows = os.name == "nt"
    proc = subprocess.Popen(command, stdin=subprocess.PIPE, start_new_session=not windows,
                            creationflags=subprocess.BELOW_NORMAL_PRIORITY_CLASS if windows else 0, **kwargs)
    close = None
    try:
        if windows:
            close = _windows_job(proc)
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


def invoke(directory, label, request, deadline, guard):
    """Use files for both directions so a full pipe cannot prevent a timeout."""
    import json

    python = ROOT / "python"
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(map(str, (python, python / "tools"))),
               PYTHONNOUSERSITE="1", PYTHONHASHSEED="0", CUBLAS_WORKSPACE_CONFIG=":4096:8",
               OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1",
               NVIDIA_TF32_OVERRIDE="0")
    directory = Path(directory)
    command = [sys.executable, "-B", "-P", "-m", "paper_supervisor_v1.worker"]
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
                else:
                    break
        require(code == 0, f"{label} worker failed ({code}), see private log")
        result = json.loads((Path(tmp) / "answer.json").read_bytes())
        guard()
        if time.monotonic_ns() > deadline:
            raise TimeoutError("job deadline exceeded")
        return result
