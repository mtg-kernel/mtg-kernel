"""Public inputs and verification shared by the two builders and their controller."""

import hashlib
import json
import mmap
import re
import stat

IMAGE = "mirror.gcr.io/library/python@sha256:3c3ba8ad4c85eb63b7568f806434f14e33370056985da7fdf2673621cb1d7e93"
TRIPLE = "x86_64-unknown-linux-gnu"
LOADER = "/lib64/ld-linux-x86-64.so.2"
LIBS = ("libc.so.6", "libgcc_s.so.1", "libm.so.6")
PROVIDERS = {**{name: name for name in LIBS}, LOADER.rsplit("/", 1)[1]: LOADER}
ORIGIN = "https://github.com/mtg-kernel/mtg-kernel.git"
BIN = "native_expanded_training_run_v1"
COMMAND = ["cargo", "build", "--locked", "--release", "--jobs", "4", "-p", "mtg-kernel",
           "--bin", BIN, "--message-format=json"]
PROFILE = {"lto": "thin", "codegen-units": 1}
TREE_CONTRACT = "git-ls-tree-r-z-path-mode-type-framed-blob-content-or-gitlink-oid-sha256/v1"
CONTROL = ("guard.py", "contract.py", "builder.py", "hosted.py")
# The controller accepts these codes only from the inspected, exited container.
BUILD_EXITS = {
    40: "builder_setup", 41: "provision", 42: "toolchain", 43: "checkout", 44: "source_before",
    45: "cargo_spawn", 46: "cargo_signal", 47: "cargo_failed", 48: "compiler_error",
    49: "cargo_evidence", 50: "source_after", 51: "artifact", 52: "elf_evidence", 53: "manifest",
    54: "source_attributes", 55: "source_eol", 56: "source_dirty", 57: "elf_provider",
    58: "elf_versions", 59: "cargo_config",
}

# Independently pinned merge and first parent. The other parent is never built.
PARENT = "b9381d5da00e770b99fba00e9e413ce015a9fa8e"
ARMS = {
    "merge": {"commit": "cd16d8dbbb09c0e9a5e90a618d9850c4d0b9f520",
              "tree": "a05cd31771e3c157331aae283f70dbf751a1a64b",
              "first_parent": PARENT, "epoch": 1796607665},
    "parent": {"commit": PARENT, "tree": "1d1cd0557d5e07d8cb6be9b1a3e67d6a1e7ced8b",
               "first_parent": "7202310ccdd5040c9b0dcdf92b6804aaa9c14705", "epoch": 1796603796},
}
INPUTS = {
    ".gitattributes": "67b24c95c7daf989fcd2991f93c2733142782ff4",
    "docs/reports/training_speedups_20261009/.gitattributes": "9262eecff324d9dcab259b5c972ab6af52e0b08e",
    "Cargo.lock": "5f65c1bf741ec943d17b3a52f47a4eab7446f13a",
    "Cargo.toml": "70af3f41f3e3fb2e057ab732b75680436866e0ec",
    "rust-toolchain.toml": "b1dd491cdce6f8b98cfe02f6807980c0dfe48784",
    "mtg-kernel/Cargo.toml": "61bce7620b749de494ca4f76f6a84b4f354dd42b",
    "mtg-kernel/build.rs": "7b60031755c8c5b0441b1b9c96fd30209974377b",
    "build_support/native_store_build_capture_v1.rs": "aa8b2e79cf239c52e88e4210a33f878d1dca9d48",
    f"mtg-kernel/src/bin/{BIN}.rs": "9738fd672989bbadb409a4172610222c34acd997",
    "data/cards_v1.json": "b24aecc1b7b71adab8243de8eda4ed007ef9fdb0",
    "data/flat_policy_v3/feature_identity.rs": "e8e586af0d630337407e53c8177ac4511a7147b2",
    "data/runtime_decks_v1.json": "c195edd4666b07471b81da58938bb451073f5fad",
}

# Both complete trees mark these two reports -text in the nested
# .gitattributes. Both attribute files are ordinary, unmodified LF inputs.
REPORTS = {
    "docs/reports/training_speedups_20261009/desktop/formal-v4-analysis.json": {
        "blob": "745af14e741a9bc30da0e219ce46025d28876b5d", "bytes": 27589,
        "sha256": "c995e6357bffee601a8cf92f93e1614971433e3616cc493b1a50488b8db66ca6"},
    "docs/reports/training_speedups_20261009/desktop/formal-v4-analysis-recovery.json": {
        "blob": "f48b1b02bb1c5c93b82d5753aa4ee89055e667a9", "bytes": 2140,
        "sha256": "4243f9bf853f1ed06297db0825712ae17204cd9973304a3afedcbcc2958d3c2c"},
}
REPORT_ATTRS = {"text": "unset", "eol": "lf", "filter": "unspecified",
                "working-tree-encoding": "unspecified", "ident": "unspecified"}

# Same distribution, target, lengths and SHA-256s as pinned-release-build/bin-only/build.sh.
COMPONENTS = {
    "rustc": [78645148, "0a6b16ca476461c6238f48efcb74a7aa08a3983e61adf587f208ba48504d87e1"],
    "cargo": [10972128, "03595624775204f80ff3a67986f69c8918e4cd311877ced635108888013a1e39"],
    "rust-std": [29846424, "74109ee2c19098f1d7122087dd338a8f643203b3ce678c9d58169db733e17a03"],
}
EMPTY_FLAGS = ("ENCODED_RUSTFLAGS", "RUSTFLAGS", "BUILD_RUSTFLAGS", "TARGET_RUSTFLAGS",
               "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "BUILD_TARGET")
MANIFEST = "BUILD-MANIFEST.json"
ARM_SCHEMA = "portable-trainer-arm/v2"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def attribute_evidence(reports):
    require(reports == REPORTS, "wrong report pins")
    return {"effective": REPORT_ATTRS, "local_overrides": False, "reports": reports}


def git_blob(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def regular(path):
    meta = path.lstat()
    require(stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1 and meta.st_size > 0,
            f"expected unique nonempty file {path.name}")
    return meta


def pin(path):
    meta = regular(path)
    with path.open("rb") as stream:
        return {"bytes": meta.st_size, "sha256": hashlib.file_digest(stream, "sha256").hexdigest()}


def write_json(path, value):
    with path.open("x", encoding="ascii") as stream:
        json.dump(value, stream, sort_keys=True, indent=2, allow_nan=False)
        stream.write("\n")


def unique_fields(pairs):
    fields = dict(pairs)
    require(len(fields) == len(pairs), "duplicate provenance field")
    return fields


def valid_sha(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value) is not None


def check_pin(value):
    require(set(value) == {"bytes", "sha256"} and type(value["bytes"]) is int and value["bytes"] > 0
            and valid_sha(value["sha256"]), "incomplete content pin")


def check_toolchain(tools):
    require(tools["components"] == COMPONENTS and tools["os"] == "bookworm"
            and tools["architecture"] == "x86_64" and tools["glibc"] == "glibc 2.36"
            and tools["gcc_march"] == "x86-64" and tools["linker_driver"] == "/usr/bin/gcc"
            and re.fullmatch(r"12\.[0-9.]+", tools["gcc"])
            and tools["ld"] == "GNU ld (GNU Binutils for Debian) 2.40",
            "wrong build userspace")
    rust = tools["rustc"].splitlines()
    require("release: 1.94.1" in rust and f"host: {TRIPLE}" in rust
            and rust[0].startswith("rustc 1.94.1 ") and tools["cargo"].startswith("cargo 1.94.1 "),
            "wrong Rust toolchain")
    cfg = set(tools["cfg"])
    features = {line for line in cfg if line.startswith("target_feature=")}
    require({'target_os="linux"', 'target_env="gnu"', 'target_arch="x86_64"', 'target_pointer_width="64"',
             'target_endian="little"', 'target_feature="sse2"'} <= cfg
            and features <= {f'target_feature="{name}"' for name in ("fxsr", "sse", "sse2", "x87")},
            "nonportable default target")
    require(set(tools["files"]) == {"rustc", "cargo", "gcc", "ld", "packages", *LIBS, LOADER},
            "missing toolchain or runtime files")
    for item in tools["files"].values():
        check_pin(item)


def elf_header(data):
    require(re.findall(r"^\s*Class:\s+(\S+)", data, re.M) == ["ELF64"]
            and re.findall(r"^\s*Data:\s+([^\n]+)", data, re.M) == ["2's complement, little endian"]
            and re.findall(r"^\s*Machine:\s+([^\n]+)", data, re.M) == ["Advanced Micro Devices X86-64"],
            "unexpected ELF header")


def elf_fields(data):
    """Parse the retained GNU readelf output identically at build and verification."""
    elf_header(data)
    require(not re.search(r"\((?:RPATH|RUNPATH|AUDIT|DEPAUDIT|FILTER|AUXILIARY)\)", data),
            "loader path override")
    interp, = re.findall(r"\[Requesting program interpreter:\s*([^\]]+)\]", data)
    isa = re.findall(r"x86 ISA needed:\s*([^\n]+)", data)
    require(len(isa) <= 1, "ambiguous x86 requirements")
    needed = re.findall(r"\(NEEDED\)\s+Shared library: \[([^\]\n]+)\]", data)
    require(len(needed) == data.count("(NEEDED)") == len(set(needed)) and "libc.so.6" in needed
            and set(needed) <= PROVIDERS.keys(), "missing, duplicate or unknown ELF dependency")
    count, = re.findall(r"Version needs section '[^']+' contains (\d+) entr(?:y|ies):", data)
    rows = data.split("Version needs section", 1)[1].split("Displaying notes found", 1)[0]
    versions, sizes = {}, {}
    provider = None
    for line in rows.splitlines():
        if "File:" in line:
            match = re.search(r"\bVersion:\s+1\s+File:\s+(\S+)\s+Cnt:\s+(\d+)\s*$", line)
            require(match and match[1] in needed and match[1] not in versions, "unexpected version provider")
            provider = match[1]
            versions[provider] = []
            sizes[provider] = int(match[2])
        elif "Name:" in line:
            match = re.search(r"\bName:\s+(\S+)\s+Flags:\s+none\s+Version:\s+\d+\s*$", line)
            require(provider and match and match[1] not in versions[provider], "ambiguous version requirement")
            versions[provider].append(match[1])
    require(int(count) == len(versions) and set(versions) == set(needed)
            and all(len(names) == sizes[lib] > 0 for lib, names in versions.items()),
            "incomplete version requirements")
    return {"format": "ELF64 little-endian x86-64", "interpreter": interp, "needed": needed,
            "isa": isa[0].strip() if isa else "no ISA note",
            "versions": {lib: sorted(names) for lib, names in versions.items()}}


def provider_versions(lib, evidence, tools):
    require(lib in PROVIDERS and set(evidence) == {"file", "readelf"}
            and evidence["file"] == tools["files"][PROVIDERS[lib]], "wrong runtime file")
    data = evidence["readelf"]
    elf_header(data)
    require(data.count("(SONAME)") == 1
            and re.findall(r"\(SONAME\)\s+Library soname: \[([^\]]+)\]", data) == [lib],
            "wrong runtime SONAME")
    count, = re.findall(r"Version definition section '[^']+' contains (\d+) entr(?:y|ies):", data)
    definitions = data.split("Version definition section", 1)[1].split("Version needs section", 1)[0]
    names = re.findall(r"\bName:\s+(\S+)", definitions)
    require(names and len(names) == int(count) == len(set(names)) and names[0] == lib,
            "incomplete version definitions")
    return set(names)


def check_abi(abi, tools):
    # The GNU ISA note is optional. Both compiler baselines are mandatory
    # even in its absence, as are the actual ELF machine and version needs.
    require(set(abi) == {"format", "interpreter", "needed", "isa", "versions", "readelf", "providers"}
            and abi["format"] == "ELF64 little-endian x86-64" and abi["interpreter"] == LOADER
            and "libc.so.6" in abi["needed"] and len(set(abi["needed"])) == len(abi["needed"])
            and set(abi["needed"]) <= PROVIDERS.keys() and abi["isa"] in ("x86-64-baseline", "no ISA note"),
            "unexpected native ABI")
    versions = abi["versions"]
    require(set(versions) == set(abi["needed"]) == set(abi["providers"]), "missing symbol versions")
    for lib, names in versions.items():
        prefix = "GCC_" if lib == "libgcc_s.so.1" else "GLIBC_"
        require(names and names == sorted(set(names)), "ambiguous version needs")
        for name in names:
            match = re.fullmatch(prefix + r"(\d+(?:\.\d+)+)", name)
            require(match is not None, "unknown symbol version")
            if prefix == "GLIBC_":
                require(tuple(map(int, match[1].split("."))) <= (2, 36), "glibc requirement above 2.36")
        require(set(names) <= provider_versions(lib, abi["providers"][lib], tools), "unavailable library version")
    check_pin(abi["readelf"])


def expected_env(arm, tree_hash):
    source = ARMS[arm]
    return {
        "MTG_KERNEL_BUILD_GIT_HEAD": source["commit"],
        "MTG_KERNEL_BUILD_GIT_TREE": source["tree"],
        "MTG_KERNEL_BUILD_GIT_CLEAN": "true",
        "MTG_KERNEL_BUILD_TRACKED_TREE_SHA256": tree_hash,
        "MTG_KERNEL_BUILD_TRACKED_TREE_CONTRACT": TREE_CONTRACT,
        "MTG_KERNEL_EFFECTIVE_TARGET_RUSTFLAGS_VARIABLE": "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
        **{"MTG_KERNEL_EFFECTIVE_" + key: "" for key in EMPTY_FLAGS},
    }


def check_run(run):
    image = run["image"]
    require(re.fullmatch("[1-9][0-9]*", run["run_id"]) and run["attempt"] == 1
            and re.fullmatch("[0-9a-f]{40}", run["control_commit"])
            and set(run["helpers"]) == set(CONTROL) and image["base"] == IMAGE
            and image["platform"] == "linux/amd64" and image["base_id"] != image["prepared_id"]
            and len(image["layers"]) >= 2, "missing or inconsistent build identity")
    for item in run["helpers"].values():
        check_pin(item)
    for value in (image["base_id"], image["prepared_id"], *image["layers"]):
        require(re.fullmatch("sha256:[0-9a-f]{64}", value), "invalid image digest")


def check_arm(arm, record, run, tools):
    check_run(run)
    require(set(record) == {"schema", "arm", "source", "run", "tools", "command", "release", "features",
                            "fresh", "abi", "build_env", "trainer"}, "ambiguous or incomplete build evidence")
    require(record["schema"] == ARM_SCHEMA and record["run"] == run and record["arm"] == arm,
            "stale or foreign build")
    source = record["source"]
    require(source["identity"] == ARMS[arm] and source["origin"] == ORIGIN and source["clean"] is True
            and source["attributes"] == attribute_evidence(REPORTS)
            and source["eol"] == "lf-with-tracked-attributes" and source["blobs"] == INPUTS,
            "wrong source or checkout")
    for key in ("tracked_tree_sha256", "checkout_sha256", "eol_sha256"):
        require(valid_sha(source[key]), "missing source evidence")
    require(set(source["files"]) == set(INPUTS), "missing inputs")
    for item in source["files"].values():
        check_pin(item)
    require(record["tools"] == tools and record["command"] == COMMAND and record["features"] == []
            and record["release"] == PROFILE and record["fresh"] is False
            and record["build_env"] == expected_env(arm, source["tracked_tree_sha256"]),
            "wrong compiler, feature, cache, flags or build identity")
    check_toolchain(tools)
    check_abi(record["abi"], tools)
    check_pin(record["trainer"])


def verify_arm(folder, arm, run, tools):
    require(folder.is_dir() and not folder.is_symlink()
            and {p.name for p in folder.iterdir()} == {BIN, MANIFEST, "readelf.txt"},
            "unexpected output set")
    path = folder / MANIFEST
    seal = pin(path)
    record = json.loads(path.read_bytes(), object_pairs_hook=unique_fields)
    check_arm(arm, record, run, tools)
    require(pin(folder / BIN) == record["trainer"] and pin(folder / "readelf.txt") == record["abi"]["readelf"],
            "changed trainer or ELF evidence")
    parsed = elf_fields((folder / "readelf.txt").read_bytes().decode("ascii"))
    require(all(record["abi"][key] == value for key, value in parsed.items()), "ELF evidence mismatch")
    # Both source revisions include these literals in the trainer's records.
    # Check the bytes independently, without invoking the program.
    with (folder / BIN).open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        require(data.find(ARMS[arm]["commit"].encode()) >= 0
                and data.find(record["source"]["tracked_tree_sha256"].encode()) >= 0
                and all(data.find(spec["commit"].encode()) < 0 for key, spec in ARMS.items() if key != arm),
                "binary does not match the source evidence")
    return record, seal


def verify_pair(out, run, tools, seals):
    require(set(seals) == set(ARMS) == {p.name for p in out.iterdir()}, "incomplete pair")
    records = {}
    for arm in ARMS:
        record, seal = verify_arm(out / arm, arm, run, tools)
        require(seal == seals[arm], "arm manifest changed after first verification")
        records[arm] = record
    a, b = records["merge"], records["parent"]
    require(a["source"]["identity"]["first_parent"] == b["source"]["identity"]["commit"]
            and a["source"]["files"] == b["source"]["files"]
            and a["source"]["tracked_tree_sha256"] != b["source"]["tracked_tree_sha256"]
            and a["source"]["checkout_sha256"] != b["source"]["checkout_sha256"]
            and a["trainer"]["sha256"] != b["trainer"]["sha256"],
            "mixed, duplicated or unrelated builds")
    for key in ("format", "interpreter", "needed", "isa", "versions", "providers"):
        require(a["abi"][key] == b["abi"][key], "ABI evidence differs between arms")
    return {arm: {"manifest": seals[arm], "trainer": record["trainer"],
                  "commit": record["source"]["identity"]["commit"]} for arm, record in records.items()}
