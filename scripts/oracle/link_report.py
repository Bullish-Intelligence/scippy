"""Detailed link difference report for two Scippy runs and the scip-python reference.

usage: python3 -I link_report.py CORPUS BASE_RUNDIR CAND_RUNDIR [--json OUT] [--markdown OUT]

BASE_RUNDIR and CAND_RUNDIR hold `scippy.scip`/`index.scip` and `scippy.trace`/`trace.tsv`.
ORACLE_DIR/ref/CORPUS.scip is the scip-python reference. The report lists, for each reference
kind, reference sites present or missing on each side, outcome changes (resolved, ambiguous,
unresolved, absent), whole target set comparisons beside overlap comparisons, and whether
scip-python can judge a disagreement (in-project target) or not (external target or no reference).
"""
import collections
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import compare  # noqa: E402
import oraclelib  # noqa: E402

KINDS = ["import", "name", "attribute", "self_cls"]
TOTAL = "total"

_lines_cache = {}


def source_lines(root, doc):
    key = (root, doc)
    if key not in _lines_cache:
        try:
            with open(os.path.join(root, doc), encoding="utf-8", errors="replace") as f:
                _lines_cache[key] = f.read().split("\n")
        except OSError:
            _lines_cache[key] = []
    return _lines_cache[key]


def text_at(root, doc, rng):
    lines = source_lines(root, doc)
    if rng[0] != rng[2] or rng[0] >= len(lines):
        return ""
    return lines[rng[0]][rng[1]:rng[3]]


def category_at(root, doc, pos, info=None):
    line_no, col = pos[1]
    lines = source_lines(root, doc)
    line = lines[line_no] if line_no < len(lines) else ""
    if info is not None:
        rng = info["rng"]
        roles = info["roles"]
        text = text_at(root, doc, rng)
        prev = line[col - 1] if col > 0 else ""
        if roles & compare.IMPORT:
            return "import"
        if text in ("self", "cls"):
            return "self_cls"
        if prev == ".":
            return "attribute"
        return "name"
    # The position is in a trace but not in the SCIP file (unresolved, or only the other side).
    prefix = line[:col]
    m = re.match(r"([A-Za-z_][A-Za-z_0-9]*)", line[col:])
    text = m.group(1) if m else ""
    if re.match(r"\s*(?:import|from)\b", line) or re.search(r"\bfrom\s+[\w.]*$", prefix):
        return "import"
    if text in ("self", "cls"):
        return "self_cls"
    if 0 < col <= len(line) and line[col - 1] == ".":
        return "attribute"
    return "name"


def load_trace(path):
    out = {}
    if not path or not os.path.exists(path):
        return out
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            parts = line.rstrip("\n").split("\t")
            if len(parts) < 2:
                continue
            m = re.match(r"(.*):(\d+):(\d+)$", parts[0])
            if not m:
                continue
            status = parts[1]
            if status == "union":
                status = "ambiguous"
            elif status == "bounded":
                status = "unresolved"
            if status not in ("resolved", "ambiguous", "unresolved"):
                status = "unresolved" if status else "absent"
            out[(m.group(1), (int(m.group(2)) - 1, int(m.group(3))))] = status
    return out


def load_side(index_path, root):
    ix, defs, refs, defpos = compare.load(index_path, root)
    positions = {}
    for pos, recs in refs.items():
        rng = recs[0][0]
        roles = 0
        syms = set()
        tokens = set()
        sites = []
        ext = set()
        for _, key, role in recs:
            roles |= role
            sym = key if isinstance(key, str) else key[1]
            syms.add(sym)
            if key in defs:
                for doc, r in defs[key]:
                    tokens.add(("def", doc, r[0], r[1]))
                    sites.append((doc, tuple(r)))
            else:
                tokens.add(("ext", sym))
                ext.add(sym)
        positions[pos] = {
            "rng": rng,
            "roles": roles,
            "tokens": frozenset(tokens),
            "sites": sites,
            "ext": ext,
            "syms": syms,
        }
    return {
        "index": ix,
        "positions": positions,
        "docs": set(ix["documents"]),
        "defpos": defpos,
    }


def by_kind():
    out = {k: collections.Counter() for k in KINDS + [TOTAL]}
    return out


def target_overlap(left, right):
    """Whether two positions have a matching target, by definition overlap or external symbol."""
    return bool(left["ext"] & right["ext"]) or compare.any_match(left["sites"], right["sites"], compare.overlap)


def target_equal(left, right):
    return left["tokens"] == right["tokens"]


def has_in_project(side):
    return any(t[0] == "def" for t in side["tokens"])


def compare_runs(root, base, cand, ref=None):
    """Compare two Scippy sides, with trace outcomes and an optional scip-python reference."""
    stats = by_kind()
    base_sites = set(base["trace"]) | set(base["positions"])
    cand_sites = set(cand["trace"]) | set(cand["positions"])
    ref_sites = set(ref["positions"]) if ref is not None else set()

    # Site presence and outcomes by kind.
    kind_of = {}
    for pos in base_sites | cand_sites | ref_sites:
        info = None
        for side in (base["positions"], cand["positions"], ref["positions"] if ref else {}):
            if pos in side:
                info = side[pos]
                break
        kind = category_at(root, pos[0], pos, info)
        kind_of[pos] = kind

    for pos in base_sites | cand_sites:
        kind = kind_of[pos]
        in_b, in_c = pos in base_sites, pos in cand_sites
        for bucket in (stats[kind], stats[TOTAL]):
            if in_b:
                bucket["base_sites"] += 1
            if in_c:
                bucket["cand_sites"] += 1
            if in_b and in_c:
                bucket["shared_sites"] += 1
                b_out = base["trace"].get(pos, "absent")
                c_out = cand["trace"].get(pos, "absent")
                bucket["outcome_%s_to_%s" % (b_out, c_out)] += 1
                if b_out != c_out:
                    bucket["outcome_changed"] += 1
            elif in_b:
                bucket["missing_in_cand_sites"] += 1
            else:
                bucket["extra_in_cand_sites"] += 1

    # Target sets at shared sites.
    changed = set()
    for pos in base_sites | cand_sites:
        kind = kind_of[pos]
        in_b, in_c = pos in base["positions"], pos in cand["positions"]
        if not (in_b and in_c):
            if pos in base_sites or pos in cand_sites:
                changed.add(pos)
            continue
        b, c = base["positions"][pos], cand["positions"][pos]
        b_has, c_has = bool(b["tokens"]), bool(c["tokens"])
        eq = target_equal(b, c)
        ov = target_overlap(b, c)
        missing = b["tokens"] - c["tokens"]
        extra = c["tokens"] - b["tokens"]
        for bucket in (stats[kind], stats[TOTAL]):
            if b_has and c_has:
                bucket["shared_with_targets"] += 1
                if eq:
                    bucket["target_set_equal"] += 1
                elif ov:
                    bucket["overlap_only"] += 1
                    if missing and extra:
                        bucket["overlap_both_missing_and_extra"] += 1
                    elif missing:
                        bucket["overlap_missing_from_cand"] += 1
                    else:
                        bucket["overlap_extra_in_cand"] += 1
                else:
                    bucket["target_set_disjoint"] += 1
                if missing:
                    bucket["sites_with_missing_targets"] += 1
                    bucket["missing_targets"] += len(missing)
                if extra:
                    bucket["sites_with_extra_targets"] += 1
                    bucket["extra_targets"] += len(extra)
            elif b_has:
                bucket["base_target_cand_no_target"] += 1
            elif c_has:
                bucket["base_no_target_cand_target"] += 1
            else:
                bucket["neither_target"] += 1
            if not eq:
                changed.add(pos)

    # Judgeability of differences against the scip-python reference.
    if ref is not None:
        for pos in base_sites | cand_sites | ref_sites:
            kind = kind_of[pos]
            in_b = pos in base_sites
            in_c = pos in cand_sites
            in_r = pos in ref_sites
            # Count only positions where the two Scippy runs differ in site or target.
            b = base["positions"].get(pos)
            c = cand["positions"].get(pos)
            differs = in_b != in_c
            if in_b and in_c:
                bt = b["tokens"] if b else frozenset()
                ct = c["tokens"] if c else frozenset()
                differs = differs or bt != ct
            if not differs:
                continue
            for bucket in (stats[kind], stats[TOTAL]):
                bucket["changed_sites"] += 1
                if not in_r:
                    bucket["ref_cannot_judge_no_reference"] += 1
                    continue
                r = ref["positions"].get(pos)
                if r is None or not has_in_project(r):
                    bucket["ref_cannot_judge_external_or_no_target"] += 1
                    continue
                bucket["ref_can_judge"] += 1
                rb = b if b is not None else {"sites": [], "tokens": frozenset(), "ext": set()}
                rc = c if c is not None else {"sites": [], "tokens": frozenset(), "ext": set()}
                ab = target_overlap(rb, r)
                ac = target_overlap(rc, r)
                if ab and ac:
                    bucket["ref_agrees_both"] += 1
                elif ab:
                    bucket["ref_agrees_base_only"] += 1
                elif ac:
                    bucket["ref_agrees_cand_only"] += 1
                else:
                    bucket["ref_agrees_neither"] += 1
                # Whole-set agreement beside overlap.
                if target_equal(rb, r):
                    bucket["ref_set_equal_base"] += 1
                if target_equal(rc, r):
                    bucket["ref_set_equal_cand"] += 1
    return stats


def score_report(root, ref, cand):
    """Reference sites and target sets for scip-python against the candidate engine."""
    stats = by_kind()
    cand_sites = set(cand["trace"]) | set(cand["positions"])
    ref_sites = set(ref["positions"])
    kind_of = {}
    for pos in ref_sites | cand_sites:
        info = cand["positions"].get(pos) or ref["positions"].get(pos)
        kind_of[pos] = category_at(root, pos[0], pos, info)

    for pos in ref_sites | cand_sites:
        kind = kind_of[pos]
        in_r, in_c = pos in ref_sites, pos in cand_sites
        for bucket in (stats[kind], stats[TOTAL]):
            if in_r:
                bucket["ref_sites"] += 1
            else:
                bucket["cand_only_sites"] += 1
            if in_c:
                bucket["cand_sites"] += 1
            else:
                bucket["ref_site_missing_in_cand"] += 1
            if in_r and in_c:
                bucket["shared_sites"] += 1
            if in_r and not in_c:
                bucket["missing_reference_sites"] += 1
                if has_in_project(ref["positions"][pos]):
                    bucket["missing_reference_sites_with_ref_target"] += 1
            if in_c and not in_r:
                bucket["extra_reference_sites"] += 1
        if not (in_r and in_c):
            if in_r and in_c:
                pass
            continue
        r = ref["positions"][pos]
        c = cand["positions"].get(pos)
        r_has = has_in_project(r)
        c_has = c is not None and has_in_project(c)
        for bucket in (stats[kind], stats[TOTAL]):
            if r_has:
                bucket["ref_in_project_sites"] += 1
            else:
                bucket["ref_external_or_no_target"] += 1
            if c_has:
                bucket["cand_in_project_sites"] += 1
            if r_has and not c_has:
                bucket["ref_target_missing_in_cand"] += 1
            if c_has and not r_has:
                bucket["cand_extra_target_ref_cannot_judge"] += 1
            if r_has and c_has:
                bucket["shared_target_sites"] += 1
                eq = target_equal(r, c)
                ov = target_overlap(r, c)
                missing = r["tokens"] - c["tokens"]
                extra = c["tokens"] - r["tokens"]
                if eq:
                    bucket["target_set_equal"] += 1
                elif ov:
                    bucket["overlap_only"] += 1
                    if missing and extra:
                        bucket["overlap_both_missing_and_extra"] += 1
                    elif missing:
                        bucket["overlap_missing_from_cand"] += 1
                    else:
                        bucket["overlap_extra_in_cand"] += 1
                else:
                    bucket["target_set_disjoint"] += 1
                if missing:
                    bucket["sites_with_missing_targets"] += 1
                    bucket["missing_targets"] += len(missing)
                if extra:
                    bucket["sites_with_extra_targets"] += 1
                    bucket["extra_targets"] += len(extra)
    return stats


def metrics_summary(corpus, rundir):
    path = os.path.join(rundir, "cmp", "metrics.json")
    summary_path = os.path.join(rundir, "cmp", "summary.json")
    if not os.path.exists(path) or not os.path.exists(summary_path):
        return None
    with open(path) as f:
        metrics = json.load(f)
    with open(summary_path) as f:
        summary = json.load(f)
    n = metrics["named"]
    stats = summary["stats"]
    sy = summary.get("by_category", {})
    return {
        "aggregate": {
            "sp_inproj": n["sp_inproj"],
            "sc_inproj": n["sc_inproj"],
            "both": n["both"],
            "strict_matched": stats.get("match_strict", 0),
            "strict_recall_pct": n["strict_recall_pct"],
            "strict_precision_pct": n["strict_precision_pct"],
            "covered_matched": stats.get("match_strict", 0) + n["multi_covered"],
            "covered_denominator_recall": n["sp_inproj"],
            "covered_denominator_precision": n["both"] + n["multi_both"],
            "covered_recall_pct": n["covered_recall_pct"],
            "covered_precision_pct": n["covered_precision_pct"],
            "multi_symbol": n["multi_symbol"],
            "multi_both": n["multi_both"],
            "multi_covered": n["multi_covered"],
            "scippy_missing": n["scippy_missing"],
            "real_wrong": n["real_wrong"],
            "owner_class_coarse": n["owner_class_coarse"],
            "import_prefix": n["import_prefix"],
            "same_name_other_class": n["same_name_other_class"],
            "sp_builtin_type_attr": n["sp_builtin_type_attr"],
            "sp_wrong": n["sp_wrong"],
        },
        "by_category": sy,
        "docs": summary["docs"],
        "ref_positions": summary["ref_positions"],
        "builtins": summary.get("builtins", {}),
    }


def count_corpus_files(corpus):
    root = oraclelib.corpus_root(corpus)
    if not os.path.isdir(root):
        return None
    return sum(1 for _, _, files in os.walk(root) for f in files if f.endswith(".py"))


def report_corpus(corpus, base_dir, cand_dir, ref_path=None):
    root = oraclelib.corpus_root(corpus)
    ref_path = ref_path or oraclelib.reference_index(corpus)
    base = load_side(oraclelib.scippy_index(base_dir), root)
    cand = load_side(oraclelib.scippy_index(cand_dir), root)
    base["trace"] = load_trace(oraclelib.scippy_trace(base_dir))
    cand["trace"] = load_trace(oraclelib.scippy_trace(cand_dir))
    ref = load_side(ref_path, root)
    ref["trace"] = {}

    engine_cmp = compare_runs(root, base, cand, ref)
    score = score_report(root, ref, cand)
    result = {
        "corpus": corpus,
        "files": {
            "corpus_py": count_corpus_files(corpus),
            "base_docs": len(base["docs"]),
            "cand_docs": len(cand["docs"]),
            "ref_docs": len(ref["docs"]),
            "base_ref_common": len(base["docs"] & ref["docs"]),
            "cand_ref_common": len(cand["docs"] & ref["docs"]),
        },
        "scores": metrics_summary(corpus, cand_dir),
        "engine_comparison": {k: dict(v) for k, v in engine_cmp.items()},
        "reference_comparison": {k: dict(v) for k, v in score.items()},
    }
    return result


def render_markdown(report):
    out = []
    out.append("## %s" % report["corpus"])
    files = report["files"]
    out.append(
        "Files: corpus .py %s; scip-python docs %s; new engine docs %s; base docs %s; "
        "new/scip-python common %s."
        % (
            files["corpus_py"],
            files["ref_docs"],
            files["cand_docs"],
            files["base_docs"],
            files["cand_ref_common"],
        )
    )
    scores = report["scores"]
    if scores:
        a = scores["aggregate"]
        out.append(
            "Aggregate: strict %.4f%% (%d/%d recall), %.4f%% (%d/%d precision); "
            "covered %.4f%% (%d/%d), %.4f%% (%d/%d); multi-symbol %d."
            % (
                a["strict_recall_pct"], a["strict_matched"], a["sp_inproj"],
                a["strict_precision_pct"], a["strict_matched"], a["both"],
                a["covered_recall_pct"], a["covered_matched"], a["covered_denominator_recall"],
                a["covered_precision_pct"], a["covered_matched"], a["covered_denominator_precision"],
                a["multi_symbol"],
            )
        )
    out.append("")
    out.append(
        "New engine compared with scip-python, by reference kind. Sites: reference sites, "
        "Scippy sites, shared sites, reference sites missing in Scippy, Scippy-only sites. "
        "Targets at shared in-project sites: whole set equal, overlap-only, disjoint; "
        "sites with missing/extra targets; reference target missing; Scippy extra target "
        "unjudgeable."
    )
    out.append(
        "| kind | ref sites | Sc sites | shared | ref missing | ref tgt missing (site) | Sc only | in-proj shared | "
        "set eq | overlap only | disjoint | missing tgt sites | extra tgt sites | ref tgt missing (shared) | extra unjudgeable |"
    )
    out.append("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
    for kind in KINDS + [TOTAL]:
        s = report["reference_comparison"].get(kind, {})
        out.append(
            "| %s | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d |"
            % (
                kind,
                s.get("ref_sites", 0), s.get("cand_sites", 0), s.get("shared_sites", 0),
                s.get("ref_site_missing_in_cand", 0),
                s.get("missing_reference_sites_with_ref_target", 0),
                s.get("cand_only_sites", 0),
                s.get("shared_target_sites", 0), s.get("target_set_equal", 0),
                s.get("overlap_only", 0), s.get("target_set_disjoint", 0),
                s.get("sites_with_missing_targets", 0), s.get("sites_with_extra_targets", 0),
                s.get("ref_target_missing_in_cand", 0),
                s.get("cand_extra_target_ref_cannot_judge", 0),
            )
        )
    out.append("")
    out.append(
        "Both engines compared on the same corpus, by reference kind. Sites: base/stack sites, "
        "new sites, missing in new, extra in new. Outcomes: shared positions whose outcome "
        "changed. Targets at shared target sites: whole set equal, overlap-only, disjoint; "
        "sites with missing/extra targets. Judge split of changed positions against scip-python."
    )
    out.append(
        "| kind | base sites | new sites | missing in new | extra in new | outcome changed | "
        "set eq | overlap only | disjoint | missing tgt sites | extra tgt sites | "
        "cannot judge (no ref) | cannot judge (external) | can judge | agrees base | agrees new | agrees both | agrees neither |"
    )
    out.append("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
    for kind in KINDS + [TOTAL]:
        s = report["engine_comparison"].get(kind, {})
        out.append(
            "| %s | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d | %d |"
            % (
                kind,
                s.get("base_sites", 0), s.get("cand_sites", 0),
                s.get("missing_in_cand_sites", 0), s.get("extra_in_cand_sites", 0),
                s.get("outcome_changed", 0),
                s.get("target_set_equal", 0), s.get("overlap_only", 0),
                s.get("target_set_disjoint", 0),
                s.get("sites_with_missing_targets", 0), s.get("sites_with_extra_targets", 0),
                s.get("ref_cannot_judge_no_reference", 0),
                s.get("ref_cannot_judge_external_or_no_target", 0),
                s.get("ref_can_judge", 0),
                s.get("ref_agrees_base_only", 0), s.get("ref_agrees_cand_only", 0),
                s.get("ref_agrees_both", 0), s.get("ref_agrees_neither", 0),
            )
        )
    out.append("")
    total = report["engine_comparison"].get(TOTAL, {})
    outcomes = {
        k: v for k, v in total.items()
        if k.startswith("outcome_") and k not in ("outcome_changed", "outcome_absent_to_absent")
    }
    if outcomes:
        out.append(
            "Outcome transitions (base -> new, total): "
            + ", ".join("%s=%d" % (k[len("outcome_"):], v) for k, v in sorted(outcomes.items()))
        )
        out.append("")
    return "\n".join(out)


def main():
    args = sys.argv[1:]
    json_out = md_out = None
    for flag in ("--json", "--markdown"):
        if flag in args:
            i = args.index(flag)
            val = args[i + 1]
            del args[i:i + 2]
            if flag == "--json":
                json_out = val
            else:
                md_out = val
    if len(args) == 1 and args[0] in oraclelib.CORPORA:
        corpus = args[0]
    elif len(args) != 3:
        raise SystemExit(__doc__)
    else:
        corpus, base_dir, cand_dir = args
    if len(args) == 3:
        report = report_corpus(corpus, base_dir, cand_dir)
    else:
        report = report_corpus(
            corpus,
            os.path.join(oraclelib.ORACLE_DIR, "baseline", corpus),
            os.path.join(oraclelib.ORACLE_DIR, "baseline", corpus),
        )
    text = render_markdown(report)
    print(text)
    if json_out:
        with open(json_out, "w") as f:
            json.dump(report, f, indent=2, sort_keys=True)
            f.write("\n")
    if md_out:
        with open(md_out, "w") as f:
            f.write(text + "\n")


if __name__ == "__main__":
    main()
