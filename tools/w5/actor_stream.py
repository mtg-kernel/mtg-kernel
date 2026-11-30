#!/usr/bin/env python3
"""Resident dispatcher for native_expanded_training_run_v1 --actor-stream.

MTG_ACTOR_STREAM_CONFIG uses the pooled hosts schema plus staging_directory
(an owned, existing directory outside the run store) and optional timeout_s.
Host prefixes and the enclosing learner reservation supply host admission.
"""

import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor

import pooled_collect as pooled

CONTROL_LIMIT = 16 << 20
CHUNK = 256 << 10


def control(stream):
    line = stream.readline(CONTROL_LIMIT + 1)
    if not line.endswith(b"\n"):
        if len(line) > CONTROL_LIMIT:
            raise ValueError("oversized actor message")
        raise EOFError("actor disconnected")
    if len(line) > CONTROL_LIMIT:
        raise ValueError("oversized actor message")
    return json.loads(line)


def send(stream, message):
    stream.write(json.dumps(message, separators=(",", ":")).encode() + b"\n")
    stream.flush()


def seed_for(episode, retry):
    if retry == 0:
        return episode["seed"]
    digest = hashlib.sha256(b"mtg-kernel-non-natural-retry-seed/v1\0")
    digest.update(episode["id"].encode() + b"\0")
    digest.update(episode["seed"].to_bytes(8, "big") + retry.to_bytes(4, "big"))
    return int.from_bytes(digest.digest()[:8], "big")


class Budget:
    """All concurrent shards reserve before writing a new slot."""

    def __init__(self, size):
        self.remaining = size
        self.lock = threading.Lock()

    def change(self, used):
        with self.lock:
            if used > self.remaining:
                raise ValueError("actor batch exceeds staging bound")
            self.remaining -= used


class Stage:
    def __init__(self, directory, whole, first, count, budget):
        self.directory = directory
        directory.mkdir()
        self.episodes = whole["episodes"]
        self.slots = range(first, first + count)
        self.budget = budget
        self.done = {}
        self.received = 0
        self.input_bytes = 0
        self.input_seconds = 0.0
        self.worker_send_seconds = 0.0
        self.last_slot_at = None

    def record(self, stream, frame):
        slot, retry = frame["slot"], frame["retry"]
        if type(slot) is not int or slot not in self.slots or type(retry) is not int or not 0 <= retry <= 2:
            raise ValueError("actor slot or retry outside shard")
        if type(frame["seed"]) is not int or frame["seed"] != seed_for(self.episodes[slot], retry):
            raise ValueError("actor seed differs from schedule and retry")
        length, expected = frame["length"], frame["sha256"]
        if type(length) is not int or not 0 < length <= 512 << 20:
            raise ValueError("invalid actor payload length")
        binding = (expected, length, retry)
        duplicate = slot in self.done
        if duplicate and self.done[slot] != binding:
            raise ValueError("conflicting actor duplicate")
        path = self.directory / f"episode-{slot:04d}.json"
        if not duplicate:
            self.budget.change(length)
        output = None
        try:
            if not duplicate:
                output = path.open("xb")
            digest = hashlib.sha256()
            left = length
            while left:
                block = stream.read(min(CHUNK, left))
                if not block:
                    raise EOFError("actor disconnected inside payload")
                digest.update(block)
                if output:
                    output.write(block)
                left -= len(block)
                self.received += len(block)
            if digest.hexdigest() != expected:
                raise ValueError("actor payload SHA-256 differs")
            if output:
                output.close()
            self.done[slot] = binding
            if not duplicate:
                self.last_slot_at = time.monotonic()
        except BaseException:
            if output:
                output.close()
                path.unlink()
            if not duplicate:
                self.budget.change(-length)
            raise

    def finish(self, frame):
        receipt = frame["receipt"]
        if (receipt["shard"] != {"first_slot": self.slots.start, "schedule_episodes": len(self.episodes)}
                or receipt["behavior_state_sha256"] != frame["state"] or receipt["complete"] is not True
                or len(self.done) != len(self.slots) or len(receipt["trajectories"]) != len(self.slots)):
            raise ValueError("actor receipt does not cover its assigned shard")
        retries = dict.fromkeys(self.slots, 0)
        if frame["ledger"] is not None:
            data = frame["ledger"].encode()
            if hashlib.sha256(data).hexdigest() != receipt["non_natural_ledger"]["sha256"]:
                raise ValueError("actor ledger SHA-256 differs")
            for entry in json.loads(data)["entries"]:
                retries[entry["slot"]] += 1
            (self.directory / "non-natural.json").write_bytes(data)
        elif receipt.get("non_natural_ledger") is not None:
            raise ValueError("missing actor ledger")
        for slot, pin in zip(self.slots, receipt["trajectories"]):
            digest, _, retry = self.done[slot]
            if pin != {"path": f"episode-{slot:04d}.json", "sha256": digest} or retry != retries[slot]:
                raise ValueError("actor receipt or retry ledger differs from streamed slots")
        (self.directory / "collection.json").write_text(json.dumps(receipt), encoding="utf8")


class Peer:
    def __init__(self, host, distributor, timeout):
        self.host = host
        self.distributor = distributor
        self.timeout = timeout
        self.process = None
        self.failed = False
        self.lock = threading.Lock()

    def start(self):
        host = self.host
        transport = self.distributor.transports[host.name]
        pin = (host.collector, host.collector_sha256)
        if transport.pin_status({pin})[pin] != "ok":
            raise ValueError(f"{host.name}: actor binary pin differs")
        argv = host.prefix + [host.collector, "--actor-stdio", host.scratch]
        if host.kind == "ssh":
            argv = transport._ssh([shlex.join(argv)])
        self.process = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def close(self):
        if self.process is not None:
            try:
                self.process.stdin.close()
            except BrokenPipeError:
                pass
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
            self.process.stdout.close()
            self.process = None

    def play(self, binding, whole, stage):
        with self.lock:
            if self.failed:
                raise EOFError(f"{self.host.name}: peer already lost")
            command = pooled.shard_command_for(whole, stage.slots.start, len(stage.slots),
                                               self.host.workers, self.host.scratch)
            try:
                if self.process is None:
                    self.start()
                if self.process.poll() is not None:
                    raise EOFError("resident actor exited between requests")
                pin_start = time.monotonic()
                try:
                    pushed = self.distributor.distribute(self.host, command)
                except RuntimeError as error:
                    if self.process.poll() is not None:
                        raise EOFError("resident actor exited during pin transfer") from error
                    raise
                stage.input_bytes += pushed
                stage.input_seconds += time.monotonic() - pin_start
                deadline = threading.Timer(self.timeout, self.process.kill)
                deadline.start()
                try:
                    send(self.process.stdin, dict(binding, command=command))
                    while True:
                        frame = control(self.process.stdout)
                        if any(frame.get(k) != v for k, v in binding.items()):
                            raise ValueError("actor frame belongs to another state or update")
                        if frame["type"] == "complete-v1":
                            stage.finish(frame)
                            stage.worker_send_seconds += frame["worker_send_seconds"]
                            return pushed
                        if frame["type"] != "record-v1":
                            raise ValueError("unknown actor frame")
                        stage.record(self.process.stdout, frame)
                finally:
                    deadline.cancel()
                    deadline.join()
            except (EOFError, BrokenPipeError, ConnectionError, subprocess.TimeoutExpired) as error:
                self.failed = True
                raise EOFError(f"{self.host.name}: actor transport lost") from error


def dispatch(request, peers, root):
    path = Path(request["path"])
    whole = json.loads(path.read_bytes())
    pooled.preflight(whole)
    if request["update"] != pooled.iteration_of(path):
        raise ValueError("update index differs from command")
    binding = {k: request[k] for k in ("batch", "update", "state")}
    sizes = pooled.plan_sizes(len(whole["episodes"]), [p.host.weight for p in peers])
    budget = Budget(request["batch_bytes"])
    stages = []
    first = 0
    for index, count in enumerate(sizes):
        if count:
            stages.append((index, Stage(root / str(first), whole, first, count, budget)))
        first += count

    def run(job):
        index, stage = job
        losses = []
        for offset in range(len(peers)):
            peer = peers[(index + offset) % len(peers)]
            try:
                peer.play(binding, whole, stage)
            except EOFError as error:
                losses.append(str(error))
                continue
            return {"host": peer.host.name, "lost": losses, "input_bytes": stage.input_bytes,
                    "input_seconds": stage.input_seconds, "worker_send_seconds": stage.worker_send_seconds,
                    "wire_payload_bytes": stage.received, "slots": len(stage.done)}
        raise RuntimeError(f"no surviving admitted actor for shard {stage.slots}: {losses}")

    started = time.monotonic()
    with ThreadPoolExecutor(max_workers=len(stages)) as pool:
        results = list(pool.map(run, stages))
    end = time.monotonic()
    last_slot_tail = end - max(s.last_slot_at for _, s in stages)
    print(json.dumps(dict(binding, actors=results, collection_seconds=end-started,
                          last_slot_tail_seconds=last_slot_tail)),
          file=sys.stderr, flush=True)
    return {"batch": binding["batch"], "directories": [str(s.directory) for _, s in stages],
            "last_slot_tail_seconds": last_slot_tail}


def main():
    config = pooled.load_hosts(Path(os.environ["MTG_ACTOR_STREAM_CONFIG"]))
    root = Path(config["staging_directory"])
    if not root.is_absolute() or not root.is_dir():
        raise ValueError("staging_directory must be an existing absolute scratch directory")
    distributor = pooled.Dispatcher(config)
    peers = [Peer(h, distributor, config.get("timeout_s", 600)) for h in config["hosts"]]
    try:
        request = sys.stdin.buffer.readline(CONTROL_LIMIT + 1)
        while request:
            if len(request) > CONTROL_LIMIT or not request.endswith(b"\n"):
                raise ValueError("invalid dispatcher request")
            # The learner sends the next command only after merge, validation
            # and update commit. An EOF also releases this private stage.
            with tempfile.TemporaryDirectory(dir=root, prefix="actor-batch-") as temp:
                reply = dispatch(json.loads(request), peers, Path(temp))
                send(sys.stdout.buffer, reply)
                request = sys.stdin.buffer.readline(CONTROL_LIMIT + 1)
    finally:
        for peer in peers:
            peer.close()


if __name__ == "__main__":
    main()
