"""Record which code the Cube trainer uses, and build a trainer guided by that profile. See README.md.

build    build the trainer and the input writer: plain, recording, or guided by a profile that fits
record   play made-up games with the recording trainer, merge, filter and describe the profile
compare  let plain and guided trainers train in turns and require the same result files
"""
import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import time
from collections import Counter, defaultdict
from pathlib import Path

# Python 3.10 or newer: the final build may run on an older system.
HERE = Path(__file__).resolve().parent
TARGET = "x86_64-unknown-linux-gnu"
FEATURES = "eternal-fixtures"
TRAINER, WRITER = "native_expanded_training_run_v1", "cube_made_up_training_inputs_v1"
# The names of the functions depend on this command and these settings, so all
# builds share them. Only the compiler flags differ, and those change no name.
COMMAND = ("cargo", "build", "--release", "--locked", "-p", "mtg-kernel", "--target", TARGET, "--features", FEATURES,
           "--bin", TRAINER, "--example", WRITER)
SETTINGS = {"CARGO_PROFILE_RELEASE_LTO": "thin", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "1", "CARGO_INCREMENTAL": "0"}
CASES = ("basic", "table")
# These functions have one version per processor type. A recording on a
# processor with AVX-512 counts the AVX2 versions as never used, and the
# compiler would then not optimize them for speed.
LEFT_OUT = ("native_policy_train_step_v1", "native_policy_value_net_v1", "deterministic_math_v1", "sha512_multi_v1")
# A game that never ends prints nothing. A training takes minutes, even while
# it records.
QUIET_SECONDS, MOST_SECONDS = 300.0, 3600.0
# How the trainer refuses a game: its encoder has no words for something in it,
# or the game did not end by the rules. At most this many games are left out.
REFUSALS = ("V9 actor-visible encoding: ", "only naturally completed games may become training trajectories")
MOST_LEFT_OUT = 24


def digest(path):
    found = hashlib.sha256()
    with open(path, "rb") as file:
        while block := file.read(1 << 20):
            found.update(block)
    return found.hexdigest()


def output_of(*command, **options):
    return subprocess.run(list(map(str, command)), check=True, capture_output=True, text=True, **options).stdout.strip()


def write_json(path, value):
    Path(path).write_bytes((json.dumps(value, indent=1, ensure_ascii=False) + "\n").encode())


def read_json(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


# Building


def compiler_flags(kind, target_cpu="", profile=None):
    if (kind == "guided") != (profile is not None):
        raise ValueError("a guided build needs a profile, and no other build takes one")
    flags = [f"-Ctarget-cpu={target_cpu}"] if target_cpu else []
    if kind == "recording":
        # The builds of C dependencies refuse this flag without a folder. The
        # runs name their own file (LLVM_PROFILE_FILE).
        flags.append("-Cprofile-generate=trainer-profile-raw")
    elif kind == "guided":
        # Without the second flag the compiler says nothing about a profile
        # that belongs to another build.
        flags += [f"-Cprofile-use={profile}", "-Cllvm-args=-pgo-warn-missing-function"]
    elif kind != "plain":
        raise ValueError(f"unknown kind of build: {kind}")
    return flags


def source_of(repository):
    return {"commit": output_of("git", "rev-parse", "HEAD", cwd=repository),
            "tree": output_of("git", "rev-parse", "HEAD^{tree}", cwd=repository),
            "changed_files": len(output_of("git", "status", "--porcelain", cwd=repository).splitlines())}


def programs_of(command):
    """The programs that a Cargo command builds: name to place in the release folder."""
    return {name: Path("examples" if option == "--example" else "", name)
            for option, name in zip(command, command[1:]) if option in ("--bin", "--example")}


def same_command(built):
    """The names of the functions depend on this. Further programs at the end change no name."""
    return built["command"][:len(COMMAND)] == list(COMMAND) and built["settings"] == SETTINGS


def build(kind, target_cpu, profile, comparison, more, repository, target, output):
    """Builds a trainer, the input writer and the programs in `more`, and keeps them with the log and a receipt.

    `profile` is the output folder of a recording, and `comparison` the report of the comparison that followed
    it. The tool runs Cargo itself, in a new target folder: a log or a program of another build would prove
    nothing about this one."""
    command = [*COMMAND, *more]
    source, rustc = source_of(repository), output_of("rustc", "-vV", cwd=repository)
    manifest = read_profile(profile, source, rustc, target_cpu) if profile else None
    if comparison:
        check_comparison(comparison, manifest)
    flags = compiler_flags(kind, target_cpu, profile / manifest["profile"]["file"] if profile else None)
    environment = {key: value for key, value in os.environ.items() if key != "RUSTFLAGS"}
    # The encoded form allows spaces in a path. C dependencies can embed the
    # build time, so it is the commit's time.
    target = Path(target).resolve()
    environment.update(SETTINGS, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CARGO_TARGET_DIR=str(target),
                       CARGO_TERM_COLOR="never",
                       SOURCE_DATE_EPOCH=output_of("git", "log", "-1", "--format=%ct", cwd=repository))
    target.mkdir(parents=True)
    output.mkdir(parents=True)
    started = time.monotonic()
    with open(output / "build-log.txt", "wb") as log:
        status = subprocess.run(command, cwd=repository, env=environment, stdout=log, stderr=subprocess.STDOUT).returncode
    if status:
        lines = (output / "build-log.txt").read_text(encoding="utf-8", errors="replace").splitlines()
        shown = [line for line in lines if not NO_PROFILE.search(line)]
        raise RuntimeError(f"the {kind} build failed with {status}:\n" + "\n".join(shown[-60:]))
    release, programs = target / TARGET / "release", {}
    fit = check_fit(output / "build-log.txt", profile / manifest["function_lists"]["file"],
                    release / TRAINER) if profile else None
    for name, place in programs_of(command).items():
        shutil.copy2(release / place, output / name)
        programs[name] = digest(output / name)
    receipt = {"kind": kind, "command": command, "settings": SETTINGS, "flags": flags, "source": source,
               "rustc": rustc, "cargo": output_of("cargo", "--version", cwd=repository), "programs": programs,
               "profile_sha256": manifest["profile"]["sha256"] if profile else None, "fit": fit,
               "comparison_sha256": digest(comparison) if comparison else None,
               "minutes": round((time.monotonic() - started) / 60, 1)}
    write_json(output / "build.json", receipt)
    return receipt


def read_program(folder):
    """The receipt of a built trainer, after a check that it describes the files next to it."""
    receipt = read_json(folder / "build.json")
    for name in (TRAINER, WRITER):
        if digest(folder / name) != receipt["programs"][name]:
            raise ValueError(f"{folder / name} is not the file that its receipt names")
        (folder / name).chmod(0o755)
    if not same_command(receipt):
        raise ValueError(f"{folder} was built with another command")
    if receipt["source"]["changed_files"]:
        raise ValueError(f"{folder} was built from a changed checkout")
    return receipt


# Playing made-up games


def read_cards(path=HERE / "cards.json"):
    """The two halves without the cards that the trainer cannot play yet."""
    data = read_json(path)
    if set(data) != {"cannot_play_yet", "recording", "timing"}:
        raise ValueError("the card file needs a recording half, a timing half and the cards that cannot be played yet")
    skipped = data.pop("cannot_play_yet")
    names = [name for half in data.values() for name in half["cards"]]
    if len(set(names)) != len(names):
        raise ValueError("a card is listed twice")
    if not set(skipped) <= set(names) or not all(skipped.values()):
        raise ValueError("a card that cannot be played yet needs a reason and a place in one half")
    return {name: dict(half, cards=[card for card in half["cards"] if card not in skipped]) for name, half in data.items()}


def write_inputs(writer, repository, half, updates, left_out, folder, environment):
    folder.mkdir(parents=True)
    write_json(folder / "request.json", {
        "repository": str(Path(repository).resolve()), "output": str(folder / "inputs"), "cards": half["cards"],
        "first_number": half["first_number"], "updates": updates, "left_out": sorted(left_out)})
    subprocess.run([str(writer), str(folder / "request.json")], check=True, env=environment, timeout=MOST_SECONDS)
    return folder / "inputs"


def play(trainer, config, environment, log, quiet_seconds=QUIET_SECONDS, most_seconds=MOST_SECONDS):
    """Runs one training. True if it ended well, False if it stopped, None if it printed nothing for too long."""
    with open(log, "wb") as output:
        child = subprocess.Popen([str(trainer), str(config)], stdout=subprocess.DEVNULL, stderr=output, env=environment)
        size, started = 0, time.monotonic()
        since = started
        while True:
            try:
                return child.wait(timeout=0.5) == 0
            except subprocess.TimeoutExpired:
                pass
            printed, now = os.path.getsize(log), time.monotonic()
            if printed != size:
                size, since = printed, now
            if now - since > quiet_seconds or now - started > most_seconds:
                child.kill()
                child.wait()
                if now - started > most_seconds:
                    raise RuntimeError(f"the training did not end within {most_seconds:.0f} s")
                return None


def refused_games(config, log, ended):
    """The games that ended a run because the trainer refused them: number to reason. `ended` is what `play` returned.

    Every other end is a fault and fails here. If another worker has a fault at the same moment, the trainer
    reports only one of the two. Nothing of such a run is used: the next try starts from the first update and
    has to end well."""
    run = read_json(config)
    iterations = Path(run["output_directory"]) / "iterations"
    update = len(list(iterations.glob("*/complete.json")))
    if update >= len(run["iterations"]):
        raise RuntimeError("the run failed after its last update")
    games = [game["episode"] for game in run["iterations"][update]["episodes"]]
    text = Path(log).read_text(encoding="utf-8", errors="replace")
    if ended is None:
        # Each game leaves a file when it ends.
        begun = set(re.findall(r"^collect parallel episode \d+/\d+ (\S+)$", text, re.M))
        kept = {int(path.stem.split("-")[1]) for path in iterations.glob(f"{update:06}/attempt-*/collect/episode-*")}
        still = [game["seed"] for place, game in enumerate(games) if game["id"] in begun and place not in kept]
        raise RuntimeError(f"the trainer printed nothing for too long, and these games are open: {still}. If one of "
                           f"them never ends, its card belongs in cannot_play_yet.\n{text[-3000:]}")
    stops = re.findall(r"collector \d+, episode (\d+): (.*)", text)
    if not stops or not all(message.startswith(REFUSALS) for _, message in stops):
        raise RuntimeError("the trainer stopped, but not because it refused a game:\n" + text[-3000:])
    return {games[int(place)]["seed"]: message.split("; decision=")[0] for place, message in stops}


def play_all(trainer, writer, repository, half, updates, work, environment):
    """Plays both cases until no game is refused. Returns the games left out and the folder of the last try.

    Later updates depend on all games before them, so each try starts from the first update. Two games in a
    row are a pair with the same decks in swapped seats, and the writer leaves out both or none."""
    left_out, first = {}, half["first_number"]
    for attempt in range(MOST_LEFT_OUT + 1):
        folder = work / f"try-{attempt}"
        inputs = write_inputs(writer, repository, half, updates, left_out, folder,
                              dict(environment, LLVM_PROFILE_FILE=str(work / "aside" / "writer-%p.profraw")))
        found = {}
        for case in CASES:
            shutil.rmtree(inputs / "run", ignore_errors=True)
            started = time.monotonic()
            ended = play(trainer, inputs / f"{case}.json",
                         dict(environment, LLVM_PROFILE_FILE=str(folder / f"{case}.profraw")), folder / f"{case}.log")
            print(f"try {attempt}, {case}: {'ended' if ended else 'stopped'} after {time.monotonic() - started:.0f} s",
                  flush=True)
            if not ended:
                found = refused_games(inputs / f"{case}.json", folder / f"{case}.log", ended)
                break
        shutil.rmtree(inputs / "run", ignore_errors=True)
        if not found:
            return left_out, folder
        print("left out: " + json.dumps(found), flush=True)
        others = {first + ((number - first) ^ 1): "the other game of its pair was refused" for number in found}
        left_out |= others | found
        shutil.rmtree(folder)
        if len(left_out) > MOST_LEFT_OUT:
            break
    raise RuntimeError(f"more than {MOST_LEFT_OUT} games would be left out: {json.dumps(left_out)}")


def settle(trainer, folder, aside):
    """The one-time check of the vector code would swamp the counts and the times, so it runs before."""
    folder.mkdir(parents=True)
    aside.mkdir(parents=True, exist_ok=True)
    environment = dict(os.environ, MTG_KERNEL_VECTOR_TANH_DIR=str(folder))
    subprocess.run([str(trainer), "--settle-vector-tanh"], check=True, timeout=MOST_SECONDS,
                   env=dict(environment, LLVM_PROFILE_FILE=str(aside / "settle.profraw")))
    if not list(folder.iterdir()):
        raise RuntimeError("the trainer kept no proof of its vector code, so every run would repeat the check")
    return environment


# The profile


def profile_tool():
    found = sorted(Path(output_of("rustc", "--print", "sysroot")).glob("lib/rustlib/*/bin/llvm-profdata"))
    if len(found) != 1:
        raise RuntimeError("install the Rust component llvm-tools")
    return found[0]


def functions(tool, profile):
    """All functions of a profile, and those that ran."""
    def names(option):
        lines = output_of(tool, "show", option, profile).splitlines()
        return [line.strip().removesuffix(":") for line in lines
                if (re.match(r"  \S.*:$", line) if option == "--all-functions" else line.strip())]
    every, ran = names("--all-functions"), names("--covered")
    total = [int(line.split()[-1]) for line in output_of(tool, "show", profile).splitlines()
             if line.startswith("Total functions:")]
    if total != [len(every)] or not set(ran) <= set(every):
        raise RuntimeError(f"the profile lists {len(every)} functions, counts {total} and names {len(ran)} that ran")
    return every, ran


def merge(tool, raw, folder):
    """The recorded profile, and the one for the compiler without the functions named in LEFT_OUT."""
    folder.mkdir(parents=True, exist_ok=True)
    recorded, profile = folder / "recorded.profdata", folder / "trainer.profdata"
    for options, output, inputs in ((), recorded, raw), ((f"--no-function={'|'.join(LEFT_OUT)}",), profile, [recorded]):
        subprocess.run([str(tool), "merge", "--num-threads=1", *options, "-o", str(output), *map(str, inputs)], check=True)
    return recorded, profile


def processor():
    try:
        text = Path("/proc/cpuinfo").read_text(encoding="utf-8")
    except OSError:
        return {"name": platform.processor(), "avx512": None}
    name = re.search(r"^model name\s*: (.*)$", text, re.M)
    return {"name": name[1] if name else platform.machine(), "avx512": bool(re.search(r"\bavx512f\b", text))}


def record(program, repository, work, output, updates):
    built = read_program(program)
    if built["kind"] != "recording" or built["source"] != source_of(repository):
        raise ValueError("the recording trainer needs to come from this checkout")
    tool = profile_tool()
    trainer, half = program / TRAINER, read_cards()["recording"]
    environment = settle(trainer, work / "tanh", work / "aside")
    left_out, last = play_all(trainer, program / WRITER, repository, half, updates, work, environment)
    recorded, profile = merge(tool, [last / f"{case}.profraw" for case in CASES], output)
    all_names, all_ran = functions(tool, recorded)
    names, ran = functions(tool, profile)
    lists = {"left_out": sorted(set(all_names) - set(names)), "ran": sorted(ran)}
    if not lists["left_out"]:
        raise RuntimeError("no number loop was left out, so nobody could check later that the profile fits")
    write_json(output / "functions.json", lists)
    manifest = {
        "schema": "mtg-kernel-trainer-profile/v1",
        "profile": {"file": profile.name, "sha256": digest(profile), "functions": len(names), "ran": len(ran)},
        "recorded": {"file": recorded.name, "sha256": digest(recorded), "functions": len(all_names), "ran": len(all_ran)},
        "function_lists": {"file": "functions.json", "sha256": digest(output / "functions.json")},
        "source": built["source"],
        "build": {key: built[key] for key in ("command", "settings", "flags", "rustc", "cargo", "programs")},
        "features": FEATURES,
        "profile_tool": output_of(tool, "--version").splitlines(),
        "cards": {"sha256": digest(HERE / "cards.json"), "used": len(half["cards"])},
        "games": {"updates": updates, "cases": list(CASES),
                  "left_out": {str(number): message for number, message in sorted(left_out.items())}},
        "processor": processor(),
        "run": {name: os.environ.get(name) for name in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT", "ImageVersion")},
    }
    write_json(output / "manifest.json", manifest)
    return manifest


# Does the profile fit the build?


def read_profile(folder, source, rustc, target_cpu):
    """The manifest of a recording, after a check of its files and of all that has to be the same in a guided build."""
    manifest = read_json(folder / "manifest.json")
    for part in ("profile", "function_lists"):
        if digest(folder / manifest[part]["file"]) != manifest[part]["sha256"]:
            raise ValueError(f"{manifest[part]['file']} is not the file that the manifest names")
    if (source["tree"], source["changed_files"]) != (manifest["source"]["tree"], 0):
        raise ValueError("the profile was recorded with another source")
    if rustc != manifest["build"]["rustc"]:
        raise ValueError("the profile was recorded with another compiler")
    if not same_command(manifest["build"]):
        raise ValueError("the profile was recorded with another Cargo command")
    recorded_for = [flag.partition("=")[2] for flag in manifest["build"]["flags"] if flag.startswith("-Ctarget-cpu=")]
    if recorded_for != ([target_cpu] if target_cpu else []):
        raise ValueError(f"the profile was recorded for processor type {recorded_for or 'none'}, not {target_cpu or 'none'}")
    return manifest


def check_comparison(file, manifest):
    """Refuses a profile unless a trainer guided by it wrote the same result files as one without it."""
    report = read_json(file)
    used = {(kind, report["profile_sha256"][name]) for name, kind in report["kinds"].items()}
    if (not manifest or report["source"] != manifest["source"]
            or used != {("plain", None), ("guided", manifest["profile"]["sha256"])}):
        raise ValueError("the comparison belongs to another profile")
    files = report["result_files"]
    if report["differences"] or set(files) != set(CASES) or min(files.values()) < 1:
        raise ValueError("the trainer with this profile wrote other result files")


NO_PROFILE = re.compile(r"no profile data available for function (\S+)")


def plain_name(name):
    """A function that only one file can see has that file's name in front."""
    return name.rpartition(";")[2]


def path_of(name):
    """The function's path without the hash that depends on the Cargo command."""
    return re.sub(r"17h[0-9a-f]{16}E.*$", "", plain_name(name))


def functions_in(program):
    """The names of the functions that a finished program contains."""
    lines = output_of("nm", "--defined-only", "--format=posix", program).splitlines()
    return {line.split()[0] for line in lines if line.split()[1] in "tTwW"}


def check_fit(log, lists, trainer):
    """Proves that the counts of the recording guided the compiler when it built this trainer.

    The compiler looks up each function by its name, and its log names each one without counts. Three things
    must hold for the functions that the finished trainer contains:
    - the log names those that were left out on purpose. Otherwise its silence about others would say nothing.
    - those that ran in the recording have exactly the recorded name.
    - the log names none of these."""
    log, lists = Path(log).read_text(encoding="utf-8", errors="replace"), read_json(lists)
    inside = functions_in(trainer)
    if re.search(r"hash mismatch", log, re.I):
        raise ValueError("the profile belongs to another version of the source")
    without = {plain_name(name) for name in NO_PROFILE.findall(log)}
    left_out = {plain_name(name) for name in lists["left_out"]} & inside
    # A generic function has one path and many hashes, so it proves nothing,
    # and neither do the generic functions of other crates.
    ran = {plain_name(name) for name in lists["ran"]}
    versions = Counter(path_of(name) for name in ran if "mtg_kernel" in name)
    ran = {name for name in ran if versions[path_of(name)] == 1}
    paths = {path_of(name) for name in inside}
    built = {name for name in ran if path_of(name) in paths}
    guided = (built & inside) - without
    report = {"left_out_on_purpose": len(left_out), "of_them_without_counts": len(left_out & without),
              "ran_in_the_recording": len(ran), "of_them_in_the_trainer": len(built), "of_them_guided": len(guided),
              "not_guided": sorted(built - guided)[:5]}
    if not left_out or len(left_out & without) < 0.9 * len(left_out):
        raise ValueError(f"the compiler does not name the functions that were left out on purpose: {report}")
    # The compiler puts many functions into their callers, so not all of them are in the trainer.
    if len(built) < 0.5 * len(ran) or not guided or len(guided) < 0.95 * len(built):
        raise ValueError(f"the counts of the recording did not reach the trainer's functions: {report}")
    return report


# Comparing trainers

# Receipts that hold times, so their own hashes differ from run to run too.
TIMED = {"collection.json", "update.json", "update-input.json", "complete.json", "completion.json"}


def all_workers(records):
    """What all workers did together. The times decide which worker does which job, so only their kinds stay."""
    kinds = sorted(sorted(f"{key}: {type(value).__name__}" for key, value in record.items()) for record in records)
    together = defaultdict(list)
    for record in records:
        for key, value in record.items():
            if key == "episode_seconds":
                if record.get("completed_episodes") != len(value):  # the sum of all workers would hide it
                    raise ValueError(f"worker {record.get('worker')} counts {record.get('completed_episodes')} games "
                                     f"and lists {len(value)}")
                together["episodes"] += [[number, type(seconds).__name__] for number, seconds in value]
            elif not key.endswith("_seconds"):
                together[key].append(value)
    return {"fields": kinds, **{key: sum(values) if key.startswith("completed_") else sorted(values)
                                for key, values in together.items()}}


def normalize(value, name, program, excepted, where=""):
    """Replaces what may differ from training to training, and notes each such field.

    Only times are taken as they are. The hash of the program, the hashes of other receipts and the jobs of
    the workers are checked here, because the comparison with another training can no longer do it."""
    if isinstance(value, dict):
        out = {}
        for key, child in value.items():
            field = f"{where}.{key}" if where else key
            if key in ("worker_timings", "collection_worker_timings"):
                excepted.add((name, field, "share of each worker"))
                out[key] = all_workers(child)
            elif key.endswith(("_seconds", "_ns", "_nanos")) and type(child) in (int, float):
                excepted.add((name, field, "time"))
                out[key] = "time"
            elif key == "executable_sha256":
                if child != program:
                    raise ValueError(f"{name} names another program than the one that wrote it: {child}")
                excepted.add((name, field, "program"))
                out[key] = "program"
            else:
                out[key] = normalize(child, name, program, excepted, field)
        if set(out) == {"path", "sha256"} and Path(out["path"]).name in TIMED:
            if digest(out["path"]) != out["sha256"]:
                raise ValueError(f"{name}: {where} names another hash than the one of {out['path']}")
            excepted.add((name, f"{where}.sha256", "hash of a receipt that holds times"))
            out["sha256"] = "timed receipt"
        return out
    if isinstance(value, list):
        return [normalize(child, name, program, excepted, f"{where}[]") for child in value]
    return value


def fingerprint(root, program):
    """Every result file: receipts field by field, all others by their hash. `program` is the trainer's hash."""
    files, excepted = {}, set()
    for path in sorted(root.rglob("*")):
        name = path.relative_to(root).as_posix()
        if path.is_file() and (path.name in TIMED or name == "run.json"):
            files[name] = normalize(read_json(path), path.name, program, excepted)
        elif path.is_file():
            files[name] = digest(path)
    return files, excepted


def differences(left, right, where=""):
    if isinstance(left, dict) and isinstance(right, dict):
        for key in sorted(set(left) | set(right)):
            if key not in left or key not in right:
                yield f"{where}/{key}: only in one run"
            else:
                yield from differences(left[key], right[key], f"{where}/{key}")
    elif isinstance(left, list) and isinstance(right, list) and len(left) == len(right):
        for index, pair in enumerate(zip(left, right)):
            yield from differences(*pair, f"{where}[{index}]")
    elif json.dumps(left) != json.dumps(right):  # for Python, False == 0 and 1 == 1.0
        yield f"{where}: {json.dumps(left)[:120]} != {json.dumps(right)[:120]}"


def seconds_per_update(output):
    """From the end of the first update to the end of the last, so the start of the program does not count."""
    ends = sorted(path.stat().st_mtime_ns for path in (output / "iterations").glob("*/complete.json"))
    if len(ends) < 2:
        raise RuntimeError("a comparison needs at least two updates")
    return (ends[-1] - ends[0]) / 1e9 / (len(ends) - 1)


def compare(programs, repository, work, results, updates, rounds):
    """`programs`: name to folder. The first program is the one that the others are compared with."""
    results.mkdir(parents=True)
    receipts = {name: read_program(folder) for name, folder in programs.items()}
    names, hashes = list(programs), {name: receipt["programs"][TRAINER] for name, receipt in receipts.items()}
    kinds = [receipt["kind"] for receipt in receipts.values()]
    if kinds[0] != "plain" or "guided" not in kinds or "recording" in kinds:
        raise ValueError(f"compare a guided trainer with a plain one, the plain one first, not {kinds}")
    if len({json.dumps(receipt["source"]) for receipt in receipts.values()}) != 1:
        raise ValueError("the trainers need the same source")
    if len(set(hashes.values())) != len(names):
        raise ValueError(f"two of the trainers are the same file: {hashes}")
    environments = {name: settle(folder / TRAINER, work / f"tanh-{name}", work / "aside")
                    for name, folder in programs.items()}
    # This first training finds the games that the trainer refuses and is not timed.
    left_out, last = play_all(programs[names[0]] / TRAINER, programs[names[0]] / WRITER, repository,
                              read_cards()["timing"], updates, work, environments[names[0]])
    report = {"source": receipts[names[0]]["source"], "processor": processor(), "updates": updates,
              "games_left_out": {str(number): message for number, message in sorted(left_out.items())},
              "kinds": dict(zip(names, kinds)),
              "flags": {name: receipt["flags"] for name, receipt in receipts.items()},
              "trainer_sha256": hashes,
              "profile_sha256": {name: receipt["profile_sha256"] for name, receipt in receipts.items()},
              "seconds_per_update": {}, "ratio_to_" + names[0]: {}, "result_files": {}, "differences": {}}
    excepted, output = set(), last / "inputs/run"
    for case in CASES:
        seconds, first = defaultdict(list), None
        for turn in range(rounds):
            for name in names if turn % 2 == 0 else names[::-1]:
                label = f"{case}-{turn + 1}-{name}"
                shutil.rmtree(output, ignore_errors=True)
                if not play(programs[name] / TRAINER, last / f"inputs/{case}.json", environments[name],
                            results / f"{label}.txt"):
                    raise RuntimeError(f"{label} stopped:\n" + (results / f"{label}.txt").read_text(errors="replace")[-3000:])
                seconds[name].append(seconds_per_update(output))
                files, found = fingerprint(output, hashes[name])
                excepted |= found
                if first is None:
                    first = files
                    report["result_files"][case] = len(files)
                different = list(differences(first, files))
                print(f"{label}: {seconds[name][-1]:.2f} s per update, {len(files)} result files, "
                      f"{len(different)} differences", flush=True)
                if different:
                    report["differences"][label] = different[:40]
        shutil.rmtree(output)
        report["seconds_per_update"][case] = {name: [round(one, 3) for one in seconds[name]] for name in names}
        report["ratio_to_" + names[0]][case] = {
            name: round(statistics.median(one / base for one, base in zip(seconds[name], seconds[names[0]])), 4)
            for name in names[1:]}
    report["fields_not_compared"] = [f"{name}: {field} ({reason})" for name, field, reason in sorted(excepted)]
    write_json(results / "comparison.json", report)
    return report


def add_commands(parser):
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("build")
    one.add_argument("--kind", choices=("plain", "recording", "guided"), required=True)
    one.add_argument("--profile", type=Path, help="output folder of the recording, for a guided build")
    one.add_argument("--comparison", type=Path, help="comparison.json of the same run: a final build has to give it")
    one.add_argument("--target-cpu", default="", help="for example x86-64-v3, empty for every x86-64 processor; "
                     "the same for the recording and the guided build")
    for option in ("--bin", "--example"):
        one.add_argument(option, action="append", default=[], metavar="NAME", help="build this program too")
    one.add_argument("--target-dir", type=Path, required=True, help="new folder for Cargo")
    two = commands.add_parser("record")
    two.add_argument("--program", type=Path, required=True, help="output folder of the recording build")
    two.add_argument("--updates", type=int, default=10)
    three = commands.add_parser("compare")
    three.add_argument("--program", action="append", required=True, metavar="NAME=FOLDER", help="give two or more")
    three.add_argument("--updates", type=int, default=15)
    three.add_argument("--rounds", type=int, default=2, help="runs of each program and case")
    for command in (one, two, three):
        command.add_argument("--repository", type=Path, default=HERE.parents[1])
        command.add_argument("--output", type=Path, required=True, help="new folder")
    for command in (two, three):
        command.add_argument("--work", type=Path, required=True, help="new folder for the runs")


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    add_commands(parser)
    given = parser.parse_args(arguments)
    repository, output = given.repository.resolve(), given.output.resolve()
    if given.command == "build":
        more = [part for name in given.bin for part in ("--bin", name)]
        more += [part for name in given.example for part in ("--example", name)]
        report = build(given.kind, given.target_cpu, given.profile and given.profile.resolve(), given.comparison, more,
                       repository, given.target_dir, output)
    elif given.command == "record":
        report = record(given.program.resolve(), repository, given.work.resolve(), output, given.updates)
    else:
        programs = {name: Path(folder).resolve() for name, _, folder in (one.partition("=") for one in given.program)}
        report = compare(programs, repository, given.work.resolve(), output, given.updates, given.rounds)
    print(json.dumps(report, indent=1))
    if report.get("differences"):
        sys.exit("the trainers wrote different results")


if __name__ == "__main__":
    main()
