#!/usr/bin/env python3
"""The kernel answers: record the full warm answer of every corpus query,
and compare two recorded runs query by query.

    answers.py record <label> [--sets hot,set40] [--runs-dir DIR]
    answers.py compare <label-a> <label-b> [--runs-dir DIR] [--ignore-settings]

`record` sends every query of `corpus/hot.txt` and `corpus/set40.txt`
(prefixed `project("<project>") `) three times, one after the other, and
keeps the third answer (the full JSON of `POST /query`) and its time.  The
canonical hashes of all three answers are kept too: a query whose three
answers are not the same is UNSTABLE in that run (the open defect of capped
kernel queries answering differently from one run to the next), and
`compare` reports it as unstable, never as a difference.

`compare` prints, per query, "identical" or a readable diff of the full
answers (nodes, edges, containment, objects, warnings, cut flags), then
every warm time above 0.5 s and above 1 s.  Lists are compared as
multisets: their order is not compared.  Exit status 1 when a stable query
differs, else 0.

`record` keeps the server's settings that change what is measured (result
cache size, trace log, query timeout, caps, start-up ANALYZE:
`askl_perf.SETTINGS`), read from the askld container by name.  `compare`
refuses (exit 2) two runs whose settings differ, or a run that does not
record them or could not read them (a remote server), naming each setting
and both values, unless `--ignore-settings` is given.

Runs live outside the repository (`--runs-dir`, default
`docs/consortium-query-algebra/perf-runs/` of the workspace): answers are
large and belong to one index upload.
"""

import argparse
import json
import os
import sys
from collections import Counter
from pathlib import Path

import askl_perf as ap

DEFAULT_RUNS = os.environ.get(
    "ASKL_PERF_RUNS", str(ap.WORKSPACE / "docs" / "consortium-query-algebra" / "perf-runs"))
SETS = ("hot", "set40")
WARM_RUN = 3


# ---------------------------------------------------------------------------
# Canonical answers
# ---------------------------------------------------------------------------

def canonical(value):
    """The answer with every list sorted (by the canonical text of its
    elements) and every object's keys sorted: what has no defined order is
    put in one."""
    if isinstance(value, dict):
        return {k: canonical(value[k]) for k in sorted(value)}
    if isinstance(value, list):
        items = [canonical(v) for v in value]
        return sorted(items, key=lambda v: json.dumps(v, sort_keys=True))
    return value


def parse_answer(status: int, body: bytes):
    """A 200 answer as JSON; anything else as its status and text."""
    if status == 200:
        try:
            return json.loads(body)
        except ValueError:
            pass
    return {"http_status": status, "body": body.decode(errors="replace")}


def answer_hash(answer) -> str:
    return ap.sha16(json.dumps(canonical(answer), sort_keys=True))


# ---------------------------------------------------------------------------
# record
# ---------------------------------------------------------------------------

def cmd_record(args) -> int:
    run_dir = Path(args.runs_dir) / args.label
    if (run_dir / "run.json").exists():
        print(f"{run_dir} already holds a run; pick another label", file=sys.stderr)
        return 2
    (run_dir / "answers").mkdir(parents=True, exist_ok=True)
    meta = {"label": args.label, "started": ap.utc_now(),
            "server": ap.server_identity(args), "index": ap.index_identity(args),
            "runs_per_query": WARM_RUN, "kept_run": WARM_RUN, "queries": []}
    print(json.dumps({"server": meta["server"], "index": meta["index"]}, indent=1))
    for set_name in args.sets.split(","):
        for n, query in enumerate(ap.read_queries(set_name)):
            text = ap.full_query(args.project, query)
            times, hashes, answer, body = [], [], None, b""
            earlier = {}
            for run in range(1, WARM_RUN + 1):
                status, body, secs = ap.post_query(args.server, text)
                answer = parse_answer(status, body)
                times.append(round(secs, 4))
                hashes.append(answer_hash(answer))
                earlier[run] = body
            name = f"{set_name}-{n:02d}"
            (run_dir / "answers" / f"{name}.json").write_bytes(body)
            if len(set(hashes)) > 1:
                # Keep the other answers of an unstable query for diagnosis.
                for run in range(1, WARM_RUN):
                    if hashes[run - 1] != hashes[-1]:
                        (run_dir / "answers" / f"{name}.run{run}.json").write_bytes(earlier[run])
            entry = {"set": set_name, "n": n, "name": name, "query": query, "sent": text,
                     "status": answer.get("http_status", 200), "times_s": times,
                     "warm_s": times[-1], "hashes": hashes, "stable": len(set(hashes)) == 1,
                     "bytes": len(body)}
            meta["queries"].append(entry)
            flag = "" if entry["stable"] else "  UNSTABLE " + " ".join(hashes)
            print(f"{times[-1]:7.3f}s  {entry['status']}  {name}  {query}{flag}", flush=True)
    meta["finished"] = ap.utc_now()
    (run_dir / "run.json").write_text(json.dumps(meta, indent=1) + "\n")
    print(f"recorded {len(meta['queries'])} queries into {run_dir}")
    return 0


# ---------------------------------------------------------------------------
# compare
# ---------------------------------------------------------------------------

def load_run(runs_dir: str, label: str):
    run_dir = Path(runs_dir) / label
    meta = json.loads((run_dir / "run.json").read_text())
    for q in meta["queries"]:
        body = (run_dir / "answers" / f"{q['name']}.json").read_bytes()
        q["answer"] = parse_answer(q["status"], body)
    return meta


def keyed(items, key):
    out = {}
    for item in items or []:
        out.setdefault(key(item), []).append(canonical(item))
    return out


def short(value, width=160) -> str:
    text = json.dumps(value, sort_keys=True)
    return text if len(text) <= width else text[:width] + "..."


def diff_keyed(name, a_items, b_items, key, out, limit=8):
    a, b = keyed(a_items, key), keyed(b_items, key)
    only_a = sorted(set(a) - set(b), key=str)
    only_b = sorted(set(b) - set(a), key=str)
    changed = sorted((k for k in set(a) & set(b) if a[k] != b[k]), key=str)
    if not (only_a or only_b or changed):
        return
    out.append(f"    {name}: {len(a_items or [])} -> {len(b_items or [])}"
               f" (only in A {len(only_a)}, only in B {len(only_b)}, changed {len(changed)})")
    for k in only_a[:limit]:
        out.append(f"      - {short(a[k][0])}")
    for k in only_b[:limit]:
        out.append(f"      + {short(b[k][0])}")
    for k in changed[:limit]:
        fields = sorted({f for x in a[k] + b[k] if isinstance(x, dict) for f in x
                         if [y.get(f) for y in a[k]] != [y.get(f) for y in b[k]]})
        out.append(f"      ~ {short(k, 80)}: fields {', '.join(fields) or '(multiplicity)'}")
        for f in fields[:3]:
            out.append(f"          A {f}={short([y.get(f) for y in a[k]], 120)}")
            out.append(f"          B {f}={short([y.get(f) for y in b[k]], 120)}")


def diff_answers(a, b) -> list:
    out = []
    if "http_status" in a or "http_status" in b:
        out.append(f"    A: {short(a, 300)}")
        out.append(f"    B: {short(b, 300)}")
        return out
    for scalar in ("truncated", "total_symbols"):
        if a.get(scalar) != b.get(scalar):
            out.append(f"    {scalar}: {a.get(scalar)} -> {b.get(scalar)}")
    if sorted(a.get("edges_truncated") or []) != sorted(b.get("edges_truncated") or []):
        out.append(f"    edges_truncated: {short(sorted(a.get('edges_truncated') or []))} -> "
                   f"{short(sorted(b.get('edges_truncated') or []))}")
    diff_keyed("nodes", a.get("nodes"), b.get("nodes"), lambda n: n.get("id"), out)
    diff_keyed("edges", a.get("edges"), b.get("edges"), lambda e: (e.get("from"), e.get("to")), out)
    diff_keyed("has_edges", a.get("has_edges"), b.get("has_edges"), lambda h: h.get("id"), out)
    diff_keyed("objects", a.get("objects"), b.get("objects"), lambda o: o.get("object_id"), out)
    wa = Counter(json.dumps(canonical(w), sort_keys=True) for w in a.get("warnings") or [])
    wb = Counter(json.dumps(canonical(w), sort_keys=True) for w in b.get("warnings") or [])
    if wa != wb:
        out.append(f"    warnings: {sum(wa.values())} -> {sum(wb.values())}")
        for w in sorted((wa - wb).elements())[:6]:
            out.append(f"      - {w[:300]}")
        for w in sorted((wb - wa).elements())[:6]:
            out.append(f"      + {w[:300]}")
    other = sorted(set(a) ^ set(b) | {k for k in set(a) & set(b) if k not in (
        "nodes", "edges", "has_edges", "objects", "warnings", "truncated", "total_symbols",
        "edges_truncated") and canonical(a[k]) != canonical(b[k])})
    for k in other:
        out.append(f"    {k}: {short(a.get(k), 120)} -> {short(b.get(k), 120)}")
    if not out:
        out.append("    (differs only in a way the sections above do not show)")
    return out


def cmd_compare(args) -> int:
    a, b = load_run(args.runs_dir, args.a), load_run(args.runs_dir, args.b)
    same_build = (a["server"].get("container_image_id")
                  and a["server"].get("container_image_id") == b["server"].get("container_image_id"))
    print(f"A = {args.a}: image {a['server'].get('container_image_id', '?')[:19]} "
          f"{a['server'].get('image_tags')}, index {a['index'].get('project_id')}/"
          f"{a['index'].get('root_layer_hash', '?')[:12]}, {a['started']}")
    print(f"B = {args.b}: image {b['server'].get('container_image_id', '?')[:19]} "
          f"{b['server'].get('image_tags')}, index {b['index'].get('project_id')}/"
          f"{b['index'].get('root_layer_hash', '?')[:12]}, {b['started']}")
    differ = ap.settings_differences(a["server"], b["server"], f"A ({args.a})", f"B ({args.b})")
    for line in differ:
        print(f"SETTINGS {line}")
    if differ and not args.ignore_settings:
        print("not compared: the two runs' servers ran with other settings, or a run does not "
              "say which (a warm time under the result cache is several times shorter and its "
              "answers do not show the instability; see perf/README.md); pass "
              "--ignore-settings to compare anyway", file=sys.stderr)
        return 2
    if a["index"].get("root_layer_hash") != b["index"].get("root_layer_hash"):
        print("WARNING: the two runs are of different index uploads; differences are expected")
    if same_build:
        print("NOTE: both runs are of the same build: any difference is instability")
    qa = {(q["set"], q["query"]): q for q in a["queries"]}
    qb = {(q["set"], q["query"]): q for q in b["queries"]}
    counts = Counter()
    for key in list(qa) + [k for k in qb if k not in qa]:
        x, y = qa.get(key), qb.get(key)
        label = f"{key[0]}: {key[1]}"
        if x is None or y is None:
            counts["missing"] += 1
            print(f"MISSING in {'A' if x is None else 'B'}  {label}")
            continue
        unstable = [r for r, q in (("A", x), ("B", y)) if not q["stable"]]
        same = answer_hash(x["answer"]) == answer_hash(y["answer"])
        if unstable:
            counts["unstable"] += 1
            print(f"UNSTABLE ({', '.join(f'{r} runs: ' + ' '.join(q['hashes']) for r, q in (('A', x), ('B', y)) if not q['stable'])}; "
                  f"kept answers {'equal' if same else 'differ'})  {label}")
        elif same:
            counts["identical"] += 1
            if args.verbose:
                print(f"identical  {label}")
        elif same_build:
            counts["unstable"] += 1
            print(f"UNSTABLE (same build, answers differ between runs)  {label}")
            print("\n".join(diff_answers(x["answer"], y["answer"])))
        else:
            counts["different"] += 1
            print(f"DIFFERENT  {label}")
            print("\n".join(diff_answers(x["answer"], y["answer"])))
    print(f"\n{counts['identical']} identical, {counts['different']} different, "
          f"{counts['unstable']} unstable, {counts['missing']} missing")
    if counts["different"] == 0 and counts["missing"] == 0:
        print("identical" + (" (but for the unstable queries above)" if counts["unstable"] else ""))
    for run_label, run in ((args.a, a), (args.b, b)):
        for bound in (1.0, 0.5):
            slow = [q for q in run["queries"] if q["warm_s"] > bound
                    and (bound == 1.0 or q["warm_s"] <= 1.0)]
            print(f"\n{run_label}: warm time above {bound} s"
                  + ("" if bound == 1.0 else " (and at most 1 s)") + f": {len(slow)}")
            for q in sorted(slow, key=lambda q: -q["warm_s"]):
                print(f"  {q['warm_s']:7.3f}s  {q['set']}: {q['query']}")
    return 1 if counts["different"] or counts["missing"] else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_common_args(parser)
    parser.add_argument("--runs-dir", default=DEFAULT_RUNS,
                        help="where runs are kept (default %(default)s)")
    sub = parser.add_subparsers(dest="cmd", required=True)
    rec = sub.add_parser("record", help="record a run")
    rec.add_argument("label")
    rec.add_argument("--sets", default=",".join(SETS),
                     help="comma-separated corpus files (default %(default)s)")
    cmp_ = sub.add_parser("compare", help="compare two runs")
    cmp_.add_argument("a")
    cmp_.add_argument("b")
    cmp_.add_argument("-v", "--verbose", action="store_true", help="list identical queries too")
    cmp_.add_argument("--ignore-settings", action="store_true",
                      help="compare even when the runs' server settings differ or are not known")
    args = parser.parse_args()
    ap.use_common_args(args)
    return cmd_record(args) if args.cmd == "record" else cmd_compare(args)


if __name__ == "__main__":
    sys.exit(main())
