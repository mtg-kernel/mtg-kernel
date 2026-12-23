"""Record which code the Cube trainer uses, and check a trainer built with that profile. See README.md.

build      build the trainer and the input writer: plain, recording or guided
record     play made-up games with the recording trainer, merge, filter and describe the profile
check-fit  prove from the log of a guided build that the compiler found the profile's functions
compare    let two or three trainers train in turns and require the same result files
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
QUIET_SECONDS = 300.0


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


def build(kind, target_cpu, profile, repository, target, output):
    """Builds one trainer and keeps it with its log and a receipt. `profile` is the output folder of a recording."""
    source, rustc = source_of(repository), output_of("rustc", "-vV", cwd=repository)
    manifest = read_profile(profile, source, rustc, target_cpu) if profile else None
    flags = compiler_flags(kind, target_cpu, profile / manifest["profile"]["file"] if profile else None)
    environment = {key: value for key, value in os.environ.items() if key != "RUSTFLAGS"}
    # The encoded form allows spaces in a path. C dependencies can embed the
    # build time, so it is the commit's time.
    environment.update(SETTINGS, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CARGO_TARGET_DIR=str(Path(target).resolve()),
                       CARGO_TERM_COLOR="never",
                       SOURCE_DATE_EPOCH=output_of("git", "log", "-1", "--format=%ct", cwd=repository))
    output.mkdir(parents=True)
    started = time.monotonic()
    with open(output / "build-log.txt", "wb") as log:
        status = subprocess.run(COMMAND, cwd=repository, env=environment, stdout=log, stderr=subprocess.STDOUT).returncode
    if status:
        lines = (output / "build-log.txt").read_text(encoding="utf-8", errors="replace").splitlines()
        shown = [line for line in lines if not NO_PROFILE.search(line)]
        raise RuntimeError(f"the {kind} build failed with {status}:\n" + "\n".join(shown[-60:]))
    fit = check_fit(output / "build-log.txt", profile) if profile else None
    release = Path(target).resolve() / TARGET / "release"
    shutil.copy2(release / TRAINER, output / "trainer")
    shutil.copy2(release / "examples" / WRITER, output / "writer")
    receipt = {"kind": kind, "command": list(COMMAND), "settings": SETTINGS, "flags": flags, "source": source,
               "rustc": rustc, "cargo": output_of("cargo", "--version", cwd=repository),
               "trainer_sha256": digest(output / "trainer"), "writer_sha256": digest(output / "writer"),
               "profile_sha256": manifest["profile"]["sha256"] if profile else None, "fit": fit,
               "minutes": round((time.monotonic() - started) / 60, 1)}
    write_json(output / "build.json", receipt)
    return receipt


def read_program(folder):
    """The receipt of a built program, after a check that it describes the files next to it."""
    receipt = read_json(folder / "build.json")
    for name in ("trainer", "writer"):
        if digest(folder / name) != receipt[f"{name}_sha256"]:
            raise ValueError(f"{folder / name} is not the file that its receipt names")
        (folder / name).chmod(0o755)
    if receipt["command"] != list(COMMAND) or receipt["settings"] != SETTINGS:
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
    subprocess.run([str(writer), str(folder / "request.json")], check=True, env=environment)
    return folder / "inputs"


def play(trainer, config, environment, log, quiet_seconds=QUIET_SECONDS):
    """Runs one training. True if it ended well, False if it stopped, None if it printed nothing for too long."""
    with open(log, "wb") as output:
        child = subprocess.Popen([str(trainer), str(config)], stdout=subprocess.DEVNULL, stderr=output, env=environment)
        size, since = 0, time.monotonic()
        while True:
            try:
                return child.wait(timeout=0.5) == 0
            except subprocess.TimeoutExpired:
                pass
            now = os.path.getsize(log)
            if now != size:
                size, since = now, time.monotonic()
            elif time.monotonic() - since > quiet_seconds:
                child.kill()
                child.wait()
                return None


def stopped_games(config, log, ended):
    """The games that ended a run early: number to message. `ended` is what `play` returned."""
    run = read_json(config)
    iterations = Path(run["output_directory"]) / "iterations"
    update = len(list(iterations.glob("*/complete.json")))
    if update >= len(run["iterations"]):
        raise RuntimeError("the run failed after its last update")
    games = [game["episode"] for game in run["iterations"][update]["episodes"]]
    text = Path(log).read_text(encoding="utf-8", errors="replace")
    if ended is None:
        # Each game leaves a file when it ends. If several are open, nobody
        # can tell which one hangs, so all of them are left out.
        begun = set(re.findall(r"^collect parallel episode \d+/\d+ (\S+)$", text, re.M))
        kept = {int(path.stem.split("-")[1]) for path in iterations.glob(f"{update:06}/attempt-*/collect/episode-*")}
        found = {game["seed"]: "did not end in time" for place, game in enumerate(games)
                 if game["id"] in begun and place not in kept}
    else:
        found = {games[int(place)]["seed"]: message.split("; decision=")[0]
                 for place, message in re.findall(r"collector \d+, episode (\d+): (.*)", text)}
    if not found:
        raise RuntimeError("the trainer stopped, but not in a game:\n" + text[-3000:])
    return found


def play_all(trainer, writer, repository, half, updates, work, most_left_out, environment, quiet_seconds=QUIET_SECONDS):
    """Plays both cases until no game stops early. Returns the games left out and the folder of the last try.

    Later updates depend on all games before them, so each try starts from the first update."""
    left_out = {}
    for attempt in range(most_left_out + 1):
        folder = work / f"try-{attempt}"
        inputs = write_inputs(writer, repository, half, updates, left_out, folder,
                              dict(environment, LLVM_PROFILE_FILE=str(work / "aside" / "writer-%p.profraw")))
        found = {}
        for case in CASES:
            shutil.rmtree(inputs / "run", ignore_errors=True)
            started = time.monotonic()
            ended = play(trainer, inputs / f"{case}.json",
                         dict(environment, LLVM_PROFILE_FILE=str(folder / f"{case}.profraw")), folder / f"{case}.log",
                         quiet_seconds)
            print(f"try {attempt}, {case}: {'ended' if ended else 'stopped'} after {time.monotonic() - started:.0f} s",
                  flush=True)
            if not ended:
                found = stopped_games(inputs / f"{case}.json", folder / f"{case}.log", ended)
                break
        shutil.rmtree(inputs / "run", ignore_errors=True)
        if not found:
            return left_out, folder
        print("left out: " + json.dumps(found), flush=True)
        left_out.update(found)
        shutil.rmtree(folder)
        if len(left_out) > most_left_out:
            break
    raise RuntimeError(f"more than {most_left_out} games stopped early: {json.dumps(left_out)}")


def settle(trainer, folder, aside):
    """The one-time check of the vector code would swamp the counts and the times, so it runs before."""
    folder.mkdir(parents=True)
    aside.mkdir(parents=True, exist_ok=True)
    environment = dict(os.environ, MTG_KERNEL_VECTOR_TANH_DIR=str(folder))
    subprocess.run([str(trainer), "--settle-vector-tanh"], check=True,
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


def record(program, repository, work, output, updates, most_left_out):
    built = read_program(program)
    if built["kind"] != "recording" or built["source"] != source_of(repository):
        raise ValueError("the recording trainer needs to come from this checkout")
    tool = profile_tool()
    trainer, half = program / "trainer", read_cards()["recording"]
    environment = settle(trainer, work / "tanh", work / "aside")
    left_out, last = play_all(trainer, program / "writer", repository, half, updates, work, most_left_out, environment)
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
        "build": {key: built[key] for key in ("command", "settings", "flags", "rustc", "cargo", "trainer_sha256")},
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
    """The manifest of a recording, after a check of its files, the source, the compiler and the processor type."""
    manifest = read_json(folder / "manifest.json")
    for part in ("profile", "function_lists"):
        if digest(folder / manifest[part]["file"]) != manifest[part]["sha256"]:
            raise ValueError(f"{manifest[part]['file']} is not the file that the manifest names")
    if (source["tree"], source["changed_files"]) != (manifest["source"]["tree"], 0):
        raise ValueError("the profile was recorded with another source")
    if rustc != manifest["build"]["rustc"]:
        raise ValueError("the profile was recorded with another compiler")
    recorded_for = [flag.partition("=")[2] for flag in manifest["build"]["flags"] if flag.startswith("-Ctarget-cpu=")]
    if recorded_for != ([target_cpu] if target_cpu else []):
        raise ValueError(f"the profile was recorded for processor type {recorded_for or 'none'}, not {target_cpu or 'none'}")
    return manifest


NO_PROFILE = re.compile(r"no profile data available for function (\S+)")


def plain_name(name):
    """A function that only one file can see has that file's name in front."""
    return name.rpartition(";")[2]


def path_of(name):
    """The function's path without the hash that depends on the Cargo command."""
    return re.sub(r"17h[0-9a-f]{16}E.*$", "", plain_name(name))


def check_fit(log, profile):
    """Proves that the compiler of a guided build knew the functions of the profile by name.

    The log names each function without a profile. Two things must hold:
    - the functions left out on purpose are named there exactly as in the
      recording. So the flag worked and both builds use the same names.
    - hardly any function that ran in the recording is named there with the
      same path and another hash."""
    log, lists = Path(log).read_text(encoding="utf-8", errors="replace"), read_json(profile / "functions.json")
    if re.search(r"hash mismatch", log, re.I):
        raise ValueError("the profile belongs to another version of the source")
    missing = {plain_name(name) for name in NO_PROFILE.findall(log)}
    left_out = {plain_name(name) for name in lists["left_out"]}
    # A generic function has one path and many hashes, so it proves nothing,
    # and neither do the generic functions of other crates.
    paths = Counter(path_of(name) for name in lists["ran"] if "mtg_kernel" in plain_name(name))
    ran = {path for path, count in paths.items() if count == 1}
    renamed = ran & {path_of(name) for name in missing}
    report = {"left_out_on_purpose": len(left_out), "of_them_reported_missing": len(left_out & missing),
              "ran_in_the_recording": len(ran), "of_them_under_another_name": len(renamed),
              "reported_missing": len(missing), "examples": sorted(renamed)[:5]}
    if not left_out or len(left_out & missing) < 0.9 * len(left_out):
        raise ValueError(f"the compiler does not name the functions that were left out on purpose: {report}")
    if not ran or len(renamed) > 0.05 * len(ran):
        raise ValueError(f"the profile's functions have other names in this build: {report}")
    return report


# Comparing trainers

# Receipts that hold times, so their own hashes differ from run to run too.
TIMED = {"collection.json", "update.json", "update-input.json", "complete.json", "completion.json"}
WORKER_LISTS = {"worker_timings", "collection_worker_timings"}
# The field that names the program which wrote a file. The source is the same,
# so nothing else about the program may differ.
PROGRAM = {"executable_sha256"}


def normalize(value, name, excepted, where=""):
    """Drops times, blanks the program's name, and notes every such field."""
    if isinstance(value, dict):
        out = {}
        for key, child in value.items():
            field = f"{where}.{key}" if where else key
            if key in WORKER_LISTS or (key.endswith(("_seconds", "_ns", "_nanos")) and isinstance(child, (int, float))):
                excepted.add((name, field, "time"))
            elif key in PROGRAM and isinstance(child, str):
                excepted.add((name, field, "program"))
                out[key] = "program"
            else:
                out[key] = normalize(child, name, excepted, field)
        if set(out) == {"path", "sha256"} and Path(out["path"]).name in TIMED:
            excepted.add((name, f"{where}.sha256", "hash of a receipt that holds times"))
            out["sha256"] = "timed receipt"
        return out
    if isinstance(value, list):
        return [normalize(child, name, excepted, f"{where}[]") for child in value]
    return value


def fingerprint(root):
    """Every result file: receipts field by field, all others by their hash."""
    files, excepted = {}, set()
    for path in sorted(root.rglob("*")):
        # The lock file is empty and only shows that a run is active.
        if not path.is_file() or path.name == "run.lock":
            continue
        name = path.relative_to(root).as_posix()
        if path.name in TIMED or name == "run.json":
            files[name] = normalize(read_json(path), path.name, excepted)
        else:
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
    elif left != right:
        yield f"{where}: {str(left)[:120]} != {str(right)[:120]}"


def seconds_per_update(output):
    """From the end of the first update to the end of the last, so the start of the program does not count."""
    ends = sorted(path.stat().st_mtime_ns for path in (output / "iterations").glob("*/complete.json"))
    if len(ends) < 2:
        raise RuntimeError("a comparison needs at least two updates")
    return (ends[-1] - ends[0]) / 1e9 / (len(ends) - 1)


def compare(programs, repository, work, results, updates, rounds, most_left_out):
    """`programs`: name to folder. The first program is the one that the others are compared with."""
    results.mkdir(parents=True)
    receipts = {name: read_program(folder) for name, folder in programs.items()}
    if len(programs) < 2 or len({json.dumps(receipt["source"]) for receipt in receipts.values()}) != 1:
        raise ValueError("compare two or more programs of the same source")
    names = list(programs)
    environments = {name: settle(folder / "trainer", work / f"tanh-{name}", work / "aside")
                    for name, folder in programs.items()}
    # This first training finds games that stop early and is not timed.
    left_out, last = play_all(programs[names[0]] / "trainer", programs[names[0]] / "writer", repository,
                              read_cards()["timing"], updates, work, most_left_out, environments[names[0]])
    report = {"source": receipts[names[0]]["source"], "processor": processor(), "updates": updates,
              "games_left_out": {str(number): message for number, message in sorted(left_out.items())},
              "flags": {name: receipt["flags"] for name, receipt in receipts.items()},
              "trainer_sha256": {name: receipt["trainer_sha256"] for name, receipt in receipts.items()},
              "seconds_per_update": {}, "ratio_to_" + names[0]: {}, "result_files": {}, "differences": {}}
    excepted, output = set(), last / "inputs/run"
    for case in CASES:
        seconds, first = defaultdict(list), None
        for turn in range(rounds):
            for name in names if turn % 2 == 0 else names[::-1]:
                label = f"{case}-{turn + 1}-{name}"
                shutil.rmtree(output, ignore_errors=True)
                if not play(programs[name] / "trainer", last / f"inputs/{case}.json", environments[name],
                            results / f"{label}.txt"):
                    raise RuntimeError(f"{label} stopped:\n" + (results / f"{label}.txt").read_text(errors="replace")[-3000:])
                seconds[name].append(seconds_per_update(output))
                files, found = fingerprint(output)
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
    one.add_argument("--target-dir", type=Path, required=True)
    two = commands.add_parser("record")
    two.add_argument("--program", type=Path, required=True, help="output folder of the recording build")
    two.add_argument("--updates", type=int, default=10)
    fit = commands.add_parser("check-fit")
    fit.add_argument("--log", type=Path, required=True)
    fit.add_argument("--profile", type=Path, required=True, help="output folder of the recording")
    three = commands.add_parser("compare")
    three.add_argument("--program", action="append", required=True, metavar="NAME=FOLDER", help="give two or more")
    three.add_argument("--updates", type=int, default=15)
    three.add_argument("--rounds", type=int, default=2, help="runs of each program and case")
    for command in (one, fit):
        command.add_argument("--target-cpu", default="", help="for example x86-64-v3, empty for every x86-64 processor; "
                             "the same for the recording and the guided build")
    for command in (one, two, fit, three):
        command.add_argument("--repository", type=Path, default=HERE.parents[1])
    for command in (one, two, three):
        command.add_argument("--output", type=Path, required=True, help="new folder")
    for command in (two, three):
        command.add_argument("--work", type=Path, required=True, help="new folder for the runs")
        command.add_argument("--most-left-out", type=int, default=12, help="fail if more games stop early")


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    add_commands(parser)
    given = parser.parse_args(arguments)
    repository = given.repository.resolve()
    if given.command == "check-fit":
        profile = given.profile.resolve()
        read_profile(profile, source_of(repository), output_of("rustc", "-vV", cwd=repository), given.target_cpu)
        report = check_fit(given.log, profile)
    else:
        output = given.output.resolve()
        if given.command == "build":
            report = build(given.kind, given.target_cpu, given.profile and given.profile.resolve(), repository,
                           given.target_dir, output)
        elif given.command == "record":
            report = record(given.program.resolve(), repository, given.work.resolve(), output, given.updates,
                            given.most_left_out)
        else:
            programs = {name: Path(folder).resolve() for name, _, folder in (one.partition("=") for one in given.program)}
            report = compare(programs, repository, given.work.resolve(), output, given.updates, given.rounds,
                             given.most_left_out)
    print(json.dumps(report, indent=1))
    if report.get("differences"):
        sys.exit("the trainers wrote different results")


if __name__ == "__main__":
    main()
