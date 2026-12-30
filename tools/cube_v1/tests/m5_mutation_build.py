"""PR4 round A4 item A: the differential mutation harness over the one M5 conformance suite.

Builds mtg-kernel/tests/fixtures/cube_v1/m5_mutation_cases.json from m5_conformance_cases.json. A fixed,
deterministic set of mutation operators is applied to every conformance case; the Rust validators
(examples/cube_training_launcher/a4_tests.rs) and the Python ones (test_m5_mutations.py) read the same
generated set, replay each mutation on its case's tree, and must give the verdict stored here, so they give
each other the same verdict.

Usage: python m5_mutation_build.py            (writes the fixture)
       python m5_mutation_build.py --check    (regenerates and compares, writes nothing)

The operators, each on the case trees' files:
- reencode: a UTF-8 byte-order mark; LF to CRLF; the whole file in UTF-16 (little-endian, with its mark); in
  JSON, one ASCII letter of the first string value as its \\u00XX escape (the same value, other bytes).
- whitespace: a space before the first member's colon; a trailing space on the first line; no final newline;
  an extra final newline; a tab for the first indentation.
- separator: U+2028 and U+2029 inside line-based text (a .jsonl file's first row, a .md file's first
  signature line, heading and JSON block).
- key: for each member of every object to depth 4 (an array is entered at its first item): the member
  absent, its value empty ("" for a scalar, [] or {}), and its value null (round B2: depth 3, was 2; round
  B3: depth 4, which reaches a q8 record's marks of each phase).
- order (round B2, every pair since round B3): in every such object, each adjacent pair of members swapped
  in turn (nested objects included, such as a receipt's files and pilot and a stop record's firing), so a
  reader that takes any key order where the other re-encodes canonically disagrees.
- number: each integer value (and an integer array's first item) at -1, at 2^64 (above u64) and at 0.5.
- extra: an unknown key, and the first member duplicated, at the start of each such object.
- type: a store file as a directory, a symlink (to a copy of its bytes outside the tree) or a FIFO, where
  the platform allows; a symlink and a FIFO take the directory's verdict (a non-regular file is never read
  as one). At an execution slot (a file standing at `exec-<e>` or `.supervisor-exec-<e>`, cases C07 and
  A23), where a directory is the valid form, a symlink and a FIFO are refused instead: neither is a
  directory by its own metadata (round B2; the Linux run found the directory's verdict wrong there). The
  pinned inputs read by path (M5-MANIFEST.md and its notes) take the content operators only.

A mutation is stored as bytes, never as an operator to re-run: a splice (offset, bytes cut, text put) of
the file's bytes, a swap of two byte ranges (`first` and `second`, each [start, end): the order class, round
B3, so a large member's text is not stored), or a whole-file "crlf"/"utf16" transcoding, each with the sha256
of its result, which both runners check before validating; or a type swap. A content operator whose result equals the original bytes,
or a file already mutated in an earlier case (the same path and bytes), adds nothing. The expected verdict is
the Python validators' at build time (test_m5_conformance.python_verdict).
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
from typing import Any, Iterator

TESTS = Path(__file__).resolve().parent
REPO = TESTS.parent.parent.parent
sys.path.insert(0, str(TESTS))
sys.path.insert(0, str(TESTS.parent))

import test_m5_conformance as conformance  # noqa: E402

FIXTURES = REPO / "mtg-kernel" / "tests" / "fixtures" / "cube_v1"
BASE = FIXTURES / "m5_conformance_cases.json"
OUT = FIXTURES / "m5_mutation_cases.json"
SCHEMA = "mtg-kernel-m5-mutations/v1"
MAX_DEPTH = 4
BIG_INT = "18446744073709551616"
SEPARATORS = (("U+2028", " "), ("U+2029", " "))
# An execution slot: a directory is its valid form (round B2).
EXEC_SLOT = re.compile(r"(?:\.supervisor-)?exec-[0-9]+")


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def pinned_input(path: str) -> bool:
    """M5-MANIFEST.md and its notes: the lead's pinned inputs, read by path and pinned by digest."""
    name = path.rsplit("/", 1)[-1]
    return name == "M5-MANIFEST.md" or name.endswith(".note.md")


# ---------------------------------------------------------------------------------------------
# The final file map of a case (its layers, then its edits), as materialize writes it.


def case_files(doc: dict, case: dict) -> dict[str, bytes]:
    files: dict[str, bytes] = {}
    for layer in case["trees"]:
        for path, text in doc["trees"][layer]["files"].items():
            if isinstance(text, dict):
                text = doc["blobs"][text["blob"]]
            files[path] = text.encode("utf-8")
    for edit in case["edits"]:
        path = edit["path"]
        if edit["op"] == "write":
            files[path] = edit["text"].encode("utf-8")
        elif edit["op"] == "remove":
            for name in [name for name in files if name == path or name.startswith(path + "/")]:
                del files[name]
        elif edit["op"] == "rename":
            for name in [name for name in files if name == path or name.startswith(path + "/")]:
                files[edit["to"] + name[len(path):]] = files.pop(name)
        elif edit["op"] not in ("mkdir", "symlink"):
            raise AssertionError(edit["op"])
    return files


# ---------------------------------------------------------------------------------------------
# A JSON scanner over bytes that keeps every value's and member's span.

WS = b" \t\r\n"


class Node:
    def __init__(self, kind: str, start: int) -> None:
        self.kind, self.start, self.end = kind, start, start
        self.members: list[tuple[str, int, int, Node]] = []  # (key, key start, colon, value)
        self.items: list[Node] = []


def _ws(data: bytes, pos: int) -> int:
    while pos < len(data) and data[pos] in WS:
        pos += 1
    return pos


def _string_end(data: bytes, pos: int) -> int:
    """`pos` at the opening quote; returns the index after the closing quote."""
    pos += 1
    while data[pos] != 0x22:
        pos += 2 if data[pos] == 0x5C else 1
    return pos + 1


def parse(data: bytes, pos: int) -> Node:
    pos = _ws(data, pos)
    byte = data[pos]
    if byte == 0x7B:  # {
        node = Node("object", pos)
        pos = _ws(data, pos + 1)
        if data[pos] == 0x7D:
            node.end = pos + 1
            return node
        while True:
            key_start = pos
            key_end = _string_end(data, pos)
            key = json.loads(data[key_start:key_end])
            colon = _ws(data, key_end)
            assert data[colon] == 0x3A
            value = parse(data, colon + 1)
            node.members.append((key, key_start, colon, value))
            pos = _ws(data, value.end)
            if data[pos] == 0x2C:
                pos = _ws(data, pos + 1)
                continue
            assert data[pos] == 0x7D
            node.end = pos + 1
            return node
    if byte == 0x5B:  # [
        node = Node("array", pos)
        pos = _ws(data, pos + 1)
        if data[pos] == 0x5D:
            node.end = pos + 1
            return node
        while True:
            item = parse(data, pos)
            node.items.append(item)
            pos = _ws(data, item.end)
            if data[pos] == 0x2C:
                pos = _ws(data, pos + 1)
                continue
            assert data[pos] == 0x5D
            node.end = pos + 1
            return node
    if byte == 0x22:
        node = Node("string", pos)
        node.end = _string_end(data, pos)
        return node
    node = Node("scalar", pos)
    end = pos
    while end < len(data) and data[end] not in WS and data[end] not in b",]}":
        end += 1
    node.end = end
    return node


def _is_int(data: bytes, node: Node) -> bool:
    text = data[node.start:node.end]
    return node.kind == "scalar" and text.lstrip(b"-").isdigit()


# ---------------------------------------------------------------------------------------------
# The operators. Each yields (class, label, op) with op a splice {"at", "cut", "put"} or a whole-file op.


def splice(at: int, cut: int, put: str) -> dict[str, Any]:
    return {"op": "splice", "at": at, "cut": cut, "put": put}


def _member_ops(data: bytes, node: Node, where: str, depth: int) -> Iterator[tuple[str, str, dict]]:
    """key, number and extra operators on object `node` and, to MAX_DEPTH, on what it holds."""
    if node.kind == "object":
        members = node.members
        if members:
            first_key, first_start, _, first_value = members[0]
            yield "extra", f"unknown key in {where or '(root)'}", splice(first_start, 0, '"zz_unknown":0,')
            text = data[first_start:first_value.end].decode("utf-8")
            yield "extra", f"duplicate key {where + '.' if where else ''}{first_key}", splice(first_start, 0, text + ",")
        else:
            yield "extra", f"unknown key in {where or '(root)'}", splice(node.start + 1, 0, '"zz_unknown":0')
        for pair in range(len(members) - 1):
            (key0, start0, _, value0), (key1, start1, _, value1) = members[pair], members[pair + 1]
            yield "order", f"{where or '(root)'}: {key1} before {key0}", {
                "op": "swap", "first": [start0, value0.end], "second": [start1, value1.end]}
        for index, (key, key_start, _, value) in enumerate(members):
            path = f"{where}.{key}" if where else key
            if len(members) == 1:
                absent = splice(key_start, value.end - key_start, "")
            elif index < len(members) - 1:
                absent = splice(key_start, members[index + 1][1] - key_start, "")
            else:
                previous_end = members[index - 1][3].end
                absent = splice(previous_end, value.end - previous_end, "")
            yield "key", f"absent {path}", absent
            original = data[value.start:value.end]
            empty = {"object": b"{}", "array": b"[]"}.get(value.kind, b'""')
            if original != empty:
                yield "key", f"empty {path}", splice(value.start, value.end - value.start, empty.decode())
            if original != b"null":
                yield "key", f"null {path}", splice(value.start, value.end - value.start, "null")
            yield from _value_ops(data, value, path, depth)


def _value_ops(data: bytes, value: Node, path: str, depth: int) -> Iterator[tuple[str, str, dict]]:
    if _is_int(data, value):
        original = data[value.start:value.end].decode()
        for label, text in (("negative", "-1"), ("above u64", BIG_INT), ("non-integer", "0.5")):
            if text != original:
                yield "number", f"{label} {path}", splice(value.start, value.end - value.start, text)
    if depth >= MAX_DEPTH:
        return
    if value.kind == "object":
        yield from _member_ops(data, value, path, depth + 1)
    elif value.kind == "array" and value.items:
        yield from _value_ops(data, value.items[0], f"{path}[0]", depth)


def _first_string(data: bytes, node: Node) -> Node | None:
    """The first non-empty string value of `node`, depth first."""
    if node.kind == "string":
        return node if node.end - node.start > 2 else None
    for child in [m[3] for m in node.members] if node.kind == "object" else node.items:
        found = _first_string(data, child)
        if found is not None:
            return found
    return None


def _document_ops(data: bytes, node: Node, prefix: str) -> Iterator[tuple[str, str, dict]]:
    """Operators on one JSON document (a file, a .jsonl row or a fenced .md block) at its offset."""
    if node.kind == "object" and node.members:
        yield "whitespace", f"{prefix}space before the first colon", splice(node.members[0][2], 0, " ")
    first = _first_string(data, node)
    if first is not None:
        content = data[first.start + 1:first.end - 1]
        for offset, byte in enumerate(content):
            if content[offset - 1:offset] == b"\\":
                break
            if chr(byte).isascii() and chr(byte).isalpha():
                at = first.start + 1 + offset
                yield "reencode", f"{prefix}first string's letter as an escape", splice(at, 1, f"\\u00{byte:02x}")
                break
    yield from _member_ops(data, node, "", 1)


def _separator_ops(data: bytes, node: Node, prefix: str) -> Iterator[tuple[str, str, dict]]:
    first = _first_string(data, node)
    if first is not None:
        at = first.start + 1 + min(1, first.end - first.start - 2)
        for name, char in SEPARATORS:
            yield "separator", f"{prefix}{name} inside the first string", splice(at, 0, char)


def signature(role: str, data: bytes, node: Node) -> str:
    """A document's structure: its role and the members the operators reach, with their value kinds. The
    document operators run once per structure, so a structure that recurs (the same receipt, record or entry
    kind in another case or execution) adds only its file operators."""
    reached: list[str] = []

    def walk(value: Node, where: str, depth: int) -> None:
        if value.kind == "object":
            for key, _, _, item in value.members:
                path = f"{where}.{key}" if where else key
                reached.append(f"{path}:{item.kind}{'#' if _is_int(data, item) else ''}")
                if depth < MAX_DEPTH:
                    walk(item, path, depth + 1)
        elif value.kind == "array" and value.items:
            walk(value.items[0], f"{where}[0]", depth)

    walk(node, "", 1)
    return role + " " + " ".join(reached)


class Seen:
    """What earlier cases of the same check already mutated: files by path and bytes, documents by structure.
    PR4 round B5 (Neon class A): keyed by the check, so a file or structure an earlier check already mutated is
    mutated again under every other check that reads it (the d8_started cases got none before)."""

    def __init__(self) -> None:
        self.files: set[tuple[str, str, str]] = set()
        self.documents: set[tuple[str, str]] = set()
        self.check = ""

    def new_document(self, role: str, data: bytes, node: Node) -> bool:
        key = (self.check, signature(role, data, node))
        if key in self.documents:
            return False
        self.documents.add(key)
        return True


def _role(path: str) -> str:
    name = path.rsplit("/", 1)[-1]
    return "".join("#" if c.isdigit() else c for c in name)


def file_ops(path: str, data: bytes, seen: Seen) -> Iterator[tuple[str, str, dict]]:
    """Every operator on one file; the caller drops results equal to the original bytes."""
    yield "reencode", "UTF-8 byte-order mark", splice(0, 0, "﻿")
    if b"\n" in data and b"\r\n" not in data:
        yield "reencode", "LF as CRLF", {"op": "crlf"}
    yield "reencode", "UTF-16 with its mark", {"op": "utf16"}
    if data.endswith(b"\n"):
        yield "whitespace", "no final newline", splice(len(data) - 1, 1, "")
    yield "whitespace", "an extra final newline", splice(len(data), 0, "\n")
    if b"\n" in data:
        yield "whitespace", "a trailing space on the first line", splice(data.index(b"\n"), 0, " ")
    if b"\n  " in data:
        at = data.index(b"\n  ") + 1
        yield "whitespace", "a tab for the first indentation", splice(at, 2, "\t")
    name = path.rsplit("/", 1)[-1]
    role = _role(path)
    if name.endswith(".json"):
        node = parse(data, 0)
        if seen.new_document(role, data, node):
            yield from _document_ops(data, node, "")
    elif name.endswith(".jsonl"):
        if data:
            end = data.index(b"\n") if b"\n" in data else len(data)
            row = parse(data[:end], 0)
            yield from _separator_ops(data[:end], row, "row 0: ")
            if seen.new_document(role, data[:end], row):
                yield from _document_ops(data[:end], row, "row 0: ")
    elif name.endswith(".md"):
        yield from _markdown_ops(data, role, seen)
    if not pinned_input(path):
        for kind in ("dir", "symlink", "fifo"):
            yield "type", f"the file as a {kind}", {"op": kind}


def _markdown_ops(data: bytes, role: str, seen: Seen) -> Iterator[tuple[str, str, dict]]:
    text_lines = data.split(b"\n")
    offset = 0
    heading = signature = None
    for line in text_lines:
        if heading is None and line.startswith(b"## "):
            heading = offset + len(line)
        if signature is None and line.startswith(b"Research lead,"):
            signature = offset + len(b"Research lead,")
        offset += len(line) + 1
    for name, char in SEPARATORS:
        if heading is not None:
            yield "separator", f"{name} ending the first heading", splice(heading, 0, char)
        if signature is not None:
            yield "separator", f"{name} inside the first signature line", splice(signature, 0, char)
    blocks = []
    start = 0
    while True:
        open_at = data.find(b"```json\n", start)
        if open_at < 0:
            break
        body = open_at + len(b"```json\n")
        close = data.index(b"\n```", body)
        blocks.append((body, close))
        start = close + 4
    for index, (body, close) in enumerate(blocks):
        node = parse(data, body)
        if node.end != close:
            continue
        if index == 0:
            yield from _separator_ops(data, node, f"block {index}: ")
        kind = next((data[v.start:v.end].decode() for k, _, _, v in node.members if k == "kind"), "")
        if seen.new_document(f"{role} {kind}", data, node):
            yield from _document_ops(data, node, f"block {index}: ")


# ---------------------------------------------------------------------------------------------
# Applying a mutation (the runners do the same, byte for byte).


def mutated_bytes(data: bytes, op: dict) -> bytes:
    if op["op"] == "swap":
        (a0, a1), (b0, b1) = op["first"], op["second"]
        return data[:a0] + data[b0:b1] + data[a1:b0] + data[a0:a1] + data[b1:]
    if op["op"] == "splice":
        return data[:op["at"]] + op["put"].encode("utf-8") + data[op["at"] + op["cut"]:]
    if op["op"] == "crlf":
        return data.replace(b"\n", b"\r\n")
    if op["op"] == "utf16":
        return b"\xff\xfe" + data.decode("utf-8").encode("utf-16-le")
    raise AssertionError(op["op"])


# The cases that read the most of their trees come first, so a file and a structure are mutated where they
# are read: a whole execution's acceptance and standings, a typed firing, an interrupted prep receipt, the
# complete bindings, and the admitted ring. The rest follow in the suite's order.
FIRST = ("B01", "B05", "A05", "A08", "A11", "A12", "A13", "A14", "A15", "C03", "C05", "D01", "D09", "D19",
         "E01")


def case_order(doc: dict) -> list[dict]:
    rank = {cid: index for index, cid in enumerate(FIRST)}
    return sorted(doc["cases"], key=lambda case: (rank.get(case["id"], len(FIRST)),
                                                  doc["cases"].index(case)))


def generate(doc: dict) -> list[dict]:
    """The mutation set, without verdicts: every file operator on the first case (in case_order) holding each
    file (by path and bytes), and the document operators once per document structure."""
    out: list[dict] = []
    seen = Seen()
    for case in case_order(doc):
        # PR4 round B4: a case with a link edit is not mutated: its link cannot be made on every platform, and
        # the conformance suite itself runs it where it can.
        if any(edit["op"] == "symlink" for edit in case["edits"]):
            continue
        seen.check = case["check"]
        for path, data in sorted(case_files(doc, case).items()):
            if (case["check"], path, sha(data)) in seen.files:
                continue
            seen.files.add((case["check"], path, sha(data)))
            for cls, label, op in file_ops(path, data, seen):
                entry = {"case": case["id"], "path": path, "class": cls, "label": label, **op}
                if op["op"] in ("splice", "swap", "crlf", "utf16"):
                    result = mutated_bytes(data, op)
                    if result == data:
                        continue
                    entry["sha256"] = sha(result)
                out.append(entry)
    for index, entry in enumerate(out, 1):
        entry["id"] = f"M{index:05d}"
    return [{"id": e.pop("id"), **e} for e in out]


# ---------------------------------------------------------------------------------------------
# Verdicts: the Python validators' on each mutated tree.


def apply(tree: Path, targets: Path, mutation: dict, original: bytes) -> bool:
    """Applies `mutation` to the materialized `tree`; False when the platform cannot make it."""
    path = tree / mutation["path"]
    op = mutation["op"]
    if op in ("splice", "swap", "crlf", "utf16"):
        data = mutated_bytes(original, mutation)
        assert sha(data) == mutation["sha256"], mutation["id"]
        path.write_bytes(data)
        return True
    if op == "dir":
        path.unlink()
        path.mkdir()
        return True
    if op == "symlink":
        target = targets / mutation["id"]
        target.write_bytes(original)
        path.unlink()
        try:
            os.symlink(target, path)
        except (OSError, NotImplementedError):
            path.write_bytes(original)
            return False
        return True
    if op == "fifo":
        if not hasattr(os, "mkfifo"):
            return False
        path.unlink()
        os.mkfifo(path)
        return True
    raise AssertionError(op)


def revert(tree: Path, mutation: dict, original: bytes) -> None:
    path = tree / mutation["path"]
    if path.is_symlink() or (path.exists() and not path.is_dir()):
        path.unlink()
    elif path.is_dir():
        path.rmdir()
    path.write_bytes(original)


def verdicts(doc: dict, mutations: list[dict]) -> list[Any]:
    """The Python verdict of every mutation; a symlink or FIFO takes the directory's verdict."""
    cases = {case["id"]: case for case in doc["cases"]}
    out: list[Any] = []
    dir_verdict: dict[tuple[str, str], Any] = {}
    with tempfile.TemporaryDirectory() as tmp:
        current = None
        tree = Path(tmp) / "tree"
        targets = Path(tmp) / "targets"
        targets.mkdir()
        for mutation in mutations:
            case = cases[mutation["case"]]
            if current != case["id"]:
                if tree.exists():
                    shutil.rmtree(tree)
                tree.mkdir()
                conformance.materialize(tree, doc, case)
                current = case["id"]
            if mutation["op"] in ("symlink", "fifo"):
                name = mutation["path"].rsplit("/", 1)[-1]
                out.append("refused" if EXEC_SLOT.fullmatch(name)
                           else dir_verdict[(case["id"], mutation["path"])])
                continue
            original = (tree / mutation["path"]).read_bytes()
            apply(tree, targets, mutation, original)
            verdict = conformance.python_verdict(tree, case)
            revert(tree, mutation, original)
            if mutation["op"] == "dir":
                dir_verdict[(case["id"], mutation["path"])] = verdict
            out.append(verdict)
    return out


def build() -> dict:
    raw = BASE.read_bytes()
    doc = json.loads(raw)
    mutations = generate(doc)
    for mutation, verdict in zip(mutations, verdicts(doc, mutations)):
        mutation["expect"] = verdict
    return {
        "schema": SCHEMA,
        "about": "PR4 round A4 item A: m5_mutation_build.py's mutations of every m5_conformance_cases.json case, "
                 "each with the verdict both validators must give",
        "base_sha256": sha(raw),
        "mutations": mutations,
    }


def render(fixture: dict) -> str:
    """One mutation per line, so a diff shows what changed."""
    head = {k: v for k, v in fixture.items() if k != "mutations"}
    lines = [json.dumps(m, ensure_ascii=True, separators=(",", ":")) for m in fixture["mutations"]]
    text = json.dumps(head, indent=2, ensure_ascii=True)[:-2]
    return text + ',\n  "mutations": [\n' + ",\n".join(lines) + "\n  ]\n}\n"


def main(argv: list[str]) -> int:
    fixture = build()
    text = render(fixture)
    if argv[1:] == ["--check"]:
        if OUT.read_bytes() != text.encode("utf-8"):
            print(f"{OUT} differs from its build", file=sys.stderr)
            return 1
        return 0
    OUT.write_bytes(text.encode("utf-8"))
    counts: dict[str, int] = {}
    for mutation in fixture["mutations"]:
        counts[mutation["class"]] = counts.get(mutation["class"], 0) + 1
    print(len(fixture["mutations"]), counts)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
