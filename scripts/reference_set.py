#!/usr/bin/env python3
"""Capture and compare the step 1 reference outputs.

The reference set is a directory outside the repository. It holds a snapshot of each input
project under `inputs/`, the SCIP file, the `--json` report, the facts database export, the exit
statuses, and a SHA-256 list. Each input has its own fresh facts database.

    scripts/reference_set.py capture --binary BIN --out DIR
    scripts/reference_set.py compare --baseline BASE --binary BIN --out DIR
    scripts/reference_set.py compare --baseline BASE --candidate DIR

A comparison checks the SCIP bytes, the exit statuses, and the report and export contents after
normalizing only the output paths and the export timestamp. `capture --inputs-from BASE` indexes
the snapshotted inputs of BASE, so later commits use the same fixed inputs.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ORACLE_DIR = Path(os.environ.get("ORACLE_DIR", Path.home() / ".local/state/scippy/oracle"))
RICH_ROOT = ORACLE_DIR / "corpora" / "rich" / "root"
EXCLUDED_SHA_SUFFIXES = ("-wal", "-shm", "-journal")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def has_python(root: Path) -> bool:
    return any(root.rglob("*.py"))


def discover_inputs(repo: Path, corpora: list[str] | None) -> list[dict]:
    """The fixed input list: every Python fixture project and the requested corpora."""
    inputs: list[dict] = []

    def add(slug: str, source: Path, **extra) -> None:
        if not source.is_dir():
            return
        inputs.append({"slug": slug, "source": str(source), **extra})

    python_fixtures = repo / "languages/python/tests/fixtures"
    if python_fixtures.is_dir():
        for path in sorted(python_fixtures.iterdir()):
            if path.is_dir() and has_python(path):
                add(f"fixtures/python/{path.name}", path)

    cli_fixtures = repo / "crates/scippy-cli/tests/fixtures"
    if cli_fixtures.is_dir():
        for path in sorted(cli_fixtures.iterdir()):
            if not path.is_dir():
                continue
            if path.name == "identity":
                # Each identity fixture is a separate project. The parent is not a project.
                for child in sorted(path.iterdir()):
                    if child.is_dir() and has_python(child):
                        add(f"fixtures/cli/identity/{child.name}", child)
            elif has_python(path):
                add(f"fixtures/cli/{path.name}", path)

    if corpora is None:
        corpora = ["rich"] if RICH_ROOT.is_dir() else []
    for corpus in corpora:
        root = ORACLE_DIR / "corpora" / corpus / "root"
        if not root.is_dir():
            raise SystemExit(
                f"missing corpus root {root}; run scripts/oracle/fetch_corpora.sh {corpus}"
            )
        add(f"corpus/{corpus}", root, package_name=corpus)

    return inputs


def run_command(command: list[str], stdout: Path, stderr: Path) -> int:
    with stdout.open("wb") as out, stderr.open("wb") as err:
        completed = subprocess.run(command, stdout=out, stderr=err, check=False)
    return completed.returncode


def command_has_flag(binary: str, flag: str) -> bool:
    completed = subprocess.run(
        [binary, "index", "--help"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        check=False,
    )
    return flag in completed.stdout


def tool_info(binary: str) -> dict:
    completed = subprocess.run(
        [binary, "--version"],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=False,
    )
    return {
        "binary": str(Path(binary).resolve()),
        "sha256": sha256(Path(binary)),
        "version_output": completed.stdout.strip(),
    }


def git_info(repo: Path) -> dict:
    def git(*args: str) -> str | None:
        completed = subprocess.run(
            ["git", "-C", str(repo), *args],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            check=False,
        )
        return completed.stdout.strip() if completed.returncode == 0 else None

    return {
        "commit": git("rev-parse", "HEAD"),
        "status": git("status", "--short"),
    }


def file_hashes(root: Path) -> dict[str, str]:
    result: dict[str, str] = {}
    for path in sorted(root.rglob("*")):
        if path.is_file():
            result[path.relative_to(root).as_posix()] = sha256(path)
    return result


def index_one(binary: str, engine: str, entry: dict, case_dir: Path) -> dict:
    case_dir.mkdir(parents=True, exist_ok=True)
    root = entry["root"]
    scip = case_dir / "index.scip"
    db = case_dir / "facts.db"
    report = case_dir / "report.json"
    stderr = case_dir / "stderr.txt"
    command = [binary, "index", str(root), "--output", str(scip), "--json",
               "--metalayer", str(db), "--no-identity"]
    if entry.get("package_name"):
        command += ["--package-name", entry["package_name"]]
    if engine and command_has_flag(binary, "--engine"):
        command += ["--engine", engine]

    index_exit = run_command(command, report, stderr)
    (case_dir / "index.exit").write_text(f"{index_exit}\n")

    export_json = case_dir / "export.json"
    export_stderr = case_dir / "export.stderr"
    if db.is_file():
        export_exit = run_command(
            [binary, "metalayer", "export", "--db", str(db), "--json"],
            export_json,
            export_stderr,
        )
        (case_dir / "export.exit").write_text(f"{export_exit}\n")
    else:
        export_exit = None
        export_json.write_text("")
        export_stderr.write_text("")
        (case_dir / "export.exit").write_text("not-run\n")

    # The SQLite sidecars are transient; remove empty ones, keep a nonempty WAL for inspection.
    for suffix in EXCLUDED_SHA_SUFFIXES:
        sidecar = Path(str(db) + suffix)
        if sidecar.exists() and sidecar.stat().st_size == 0:
            sidecar.unlink()

    return {
        **entry,
        "index_exit": index_exit,
        "export_exit": export_exit,
        "command": command,
        "options": {
            "engine": engine if "--engine" in command else None,
            "metalayer": True,
            "identity": False,
            "json": True,
        },
    }


def write_sha_list(out: Path) -> None:
    lines = []
    cases = out / "cases"
    if cases.is_dir():
        for path in sorted(cases.rglob("*")):
            if not path.is_file():
                continue
            rel = path.relative_to(out).as_posix()
            if rel.endswith(EXCLUDED_SHA_SUFFIXES):
                continue
            lines.append(f"{sha256(path)}  {rel}")
    (out / "SHA256SUMS").write_text("\n".join(lines) + ("\n" if lines else ""))


def capture(args: argparse.Namespace) -> int:
    out = Path(args.out).resolve()
    if out.exists() and any(out.iterdir()):
        raise SystemExit(f"output directory is not empty: {out}")
    out.mkdir(parents=True, exist_ok=True)

    binary = str(Path(args.binary).resolve())
    if not Path(binary).is_file():
        raise SystemExit(f"binary not found: {binary}")

    if args.inputs_from:
        base = Path(args.inputs_from).resolve()
        base_manifest = json.loads((base / "manifest.json").read_text())
        inputs = []
        for item in base_manifest["inputs"]:
            inputs.append(
                {
                    "slug": item["slug"],
                    "source": item["source"],
                    "snapshot": item["snapshot"],
                    "root": str(base / item["snapshot"]),
                    **({"package_name": item["package_name"]} if item.get("package_name") else {}),
                }
            )
        copy_inputs = False
    else:
        sources = discover_inputs(REPO, args.corpus)
        inputs = []
        for item in sources:
            source = Path(item["source"])
            if item.get("package_name"):
                # Keep the rich corpus at the fixed snapshot path under this set.
                snapshot = f"inputs/{item['slug']}"
            else:
                snapshot = f"inputs/{item['slug']}"
            destination = out / snapshot
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copytree(source, destination, symlinks=True)
            hashes = file_hashes(destination)
            inputs.append(
                {
                    "slug": item["slug"],
                    "source": (
                        source.resolve().relative_to(REPO).as_posix()
                        if source.resolve().is_relative_to(REPO)
                        else str(source.resolve())
                    ),
                    "snapshot": snapshot,
                    "root": str(destination),
                    "input_files": hashes,
                    **({"package_name": item["package_name"]} if item.get("package_name") else {}),
                }
            )
        copy_inputs = True

    cases = []
    for item in inputs:
        slug = item["slug"]
        print(f"indexing {slug}", flush=True)
        case = index_one(binary, args.engine, item, out / "cases" / slug)
        case.pop("root", None)
        cases.append(case)

    manifest = {
        "format_version": 1,
        "created_with": tool_info(binary),
        "git": git_info(REPO),
        "options": {
            "engine": args.engine,
            "metalayer": True,
            "no_identity": True,
            "json": True,
            "package_name": "corpus package name for corpora, default elsewhere",
            "fact_database": "fresh per input",
        },
        "inputs": [
            {k: v for k, v in item.items() if k != "root"} for item in inputs
        ],
        "cases": cases,
        "copied_inputs": copy_inputs,
    }
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    write_sha_list(out)
    print(f"reference set in {out} ({len(cases)} cases)")
    return 0


def normalize_report(value: dict, case_dir_name: str) -> dict:
    if isinstance(value, dict):
        normalized = {}
        for key, item in value.items():
            if key == "output" and isinstance(item, dict) and "scip" in item:
                item = {**item, "scip": "<CASE>/index.scip"}
            elif key == "metalayer" and isinstance(item, dict) and "database" in item:
                item = {**item, "database": "<CASE>/facts.db"}
            normalized[key] = normalize_report(item, case_dir_name)
        return normalized
    if isinstance(value, list):
        return [normalize_report(item, case_dir_name) for item in value]
    return value


def normalize_export(value: dict) -> dict:
    if isinstance(value, dict):
        normalized = {}
        for key, item in value.items():
            if key == "created_at":
                item = "<TIMESTAMP>"
            elif key == "project_root":
                item = "<PROJECT_ROOT>"
            else:
                item = normalize_export(item)
            normalized[key] = item
        return normalized
    if isinstance(value, list):
        return [normalize_export(item) for item in value]
    return value


def load_json(path: Path):
    return json.loads(path.read_text())


def first_difference(left, right, path="$"):
    if type(left) is not type(right):
        return f"{path}: type {type(left).__name__} != {type(right).__name__}"
    if isinstance(left, dict):
        for key in sorted(set(left) | set(right)):
            if key not in left:
                return f"{path}.{key}: only in candidate"
            if key not in right:
                return f"{path}.{key}: only in baseline"
            diff = first_difference(left[key], right[key], f"{path}.{key}")
            if diff:
                return diff
        return None
    if isinstance(left, list):
        if len(left) != len(right):
            return f"{path}: length {len(left)} != {len(right)}"
        for index, (a, b) in enumerate(zip(left, right)):
            diff = first_difference(a, b, f"{path}[{index}]")
            if diff:
                return diff
        return None
    if left != right:
        return f"{path}: {left!r} != {right!r}"
    return None


def compare_sets(base: Path, cand: Path) -> dict:
    base_manifest = load_json(base / "manifest.json")
    cand_manifest = load_json(cand / "manifest.json")
    base_slugs = [item["slug"] for item in base_manifest["cases"]]
    cand_slugs = [item["slug"] for item in cand_manifest["cases"]]
    result = {
        "baseline": str(base),
        "candidate": str(cand),
        "case_count": len(base_slugs),
        "missing_cases": sorted(set(base_slugs) - set(cand_slugs)),
        "extra_cases": sorted(set(cand_slugs) - set(base_slugs)),
        "cases": {},
    }
    all_equal = not result["missing_cases"] and not result["extra_cases"]
    for slug in base_slugs:
        if slug not in cand_slugs:
            continue
        b = base / "cases" / slug
        c = cand / "cases" / slug
        case = {"equal": True, "differences": []}
        for name in ("index.exit", "export.exit"):
            bv, cv = (b / name).read_text() if (b / name).exists() else None, (
                (c / name).read_text() if (c / name).exists() else None
            )
            if bv != cv:
                case["differences"].append(f"{name}: {bv!r} != {cv!r}")
        bscip, cscip = b / "index.scip", c / "index.scip"
        if bscip.exists() != cscip.exists():
            case["differences"].append(
                f"index.scip existence: {bscip.exists()} != {cscip.exists()}"
            )
        elif bscip.exists():
            bbytes, cbytes = bscip.read_bytes(), cscip.read_bytes()
            if bbytes != cbytes:
                case["differences"].append(
                    "index.scip bytes differ: "
                    f"{sha256(bscip)} ({len(bbytes)} bytes) != "
                    f"{sha256(cscip)} ({len(cbytes)} bytes)"
                )
        for name, normalizer in (
            ("report.json", normalize_report),
            ("export.json", normalize_export),
        ):
            bp, cp = b / name, c / name
            if not bp.exists() or not cp.exists():
                continue
            bjson = load_json(bp)
            cjson = load_json(cp)
            if normalizer is normalize_report:
                bjson = normalizer(bjson, slug)
                cjson = normalizer(cjson, slug)
            else:
                bjson = normalizer(bjson)
                cjson = normalizer(cjson)
            diff = first_difference(bjson, cjson)
            if diff:
                case["differences"].append(f"{name}: {diff}")
        if case["differences"]:
            case["equal"] = False
            all_equal = False
        result["cases"][slug] = case
    result["equal"] = all_equal
    return result


def compare_command(args: argparse.Namespace) -> int:
    base = Path(args.baseline).resolve()
    if args.binary:
        if not args.out:
            raise SystemExit("--binary needs --out")
        code = capture(
            argparse.Namespace(
                binary=args.binary,
                out=args.out,
                engine=args.engine,
                inputs_from=str(base),
                corpus=None,
            )
        )
        if code != 0:
            return code
        cand = Path(args.out).resolve()
    elif args.candidate:
        cand = Path(args.candidate).resolve()
    else:
        raise SystemExit("give --candidate DIR or --binary BIN --out DIR")

    result = compare_sets(base, cand)
    if args.json:
        Path(args.json).write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    differing = [slug for slug, case in result["cases"].items() if not case["equal"]]
    print(
        f"compared {result['case_count']} cases: "
        f"{len(differing)} differ, "
        f"missing {len(result['missing_cases'])}, extra {len(result['extra_cases'])}"
    )
    for slug in differing:
        print(f"DIFF {slug}")
        for difference in result["cases"][slug]["differences"][:4]:
            print(f"  {difference}")
        if len(result["cases"][slug]["differences"]) > 4:
            print(f"  ... {len(result['cases'][slug]['differences']) - 4} more")
    for slug in result["missing_cases"]:
        print(f"MISSING {slug}")
    for slug in result["extra_cases"]:
        print(f"EXTRA {slug}")
    return 0 if result["equal"] else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    cap = sub.add_parser("capture", help="capture a reference set with one binary")
    cap.add_argument("--binary", required=True)
    cap.add_argument("--out", required=True)
    cap.add_argument("--engine", default="scippy")
    cap.add_argument("--corpus", action="append", default=None)
    cap.add_argument("--inputs-from", help="reuse the inputs snapshot and manifest of this set")
    cap.set_defaults(func=capture)

    comp = sub.add_parser("compare", help="compare two sets, or capture and compare")
    comp.add_argument("--baseline", required=True)
    comp.add_argument("--candidate")
    comp.add_argument("--binary")
    comp.add_argument("--out")
    comp.add_argument("--engine", default="scippy")
    comp.add_argument("--json")
    comp.set_defaults(func=compare_command)

    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
