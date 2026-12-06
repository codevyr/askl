#!/usr/bin/env python3
"""Every read against its estimate (unit E6): record what the estimator said
of every placed read of every corpus query and what the read kept, check the
claims, and compare two recorded runs.

    estimates.py record <label> [--sets hot,set40] [--pause S] [--runs-dir DIR]
    estimates.py compare <label-a> <label-b> [--runs-dir DIR]

`record` sends every query of the corpus sets (after `context
project("<project>"); `) once, as `POST /query?format=explain&sections=all`,
keeps each explanation (`explain/<set>-<n>.txt`) and parses its placed reads
(`Rk = read …` and `Sk = read …`): what the estimator said before the read
(`work=`, `kept=`, `known=`) and what the read kept (`actual=`), as the
explanation's legend defines them (`askld/src/explain/vocab.rs`).  It writes
one line per read to `reads.jsonl` (query, read, provenance of work and kept,
estimate, actual) and prints:

- how many reads there are by provenance (`known=` of work, and of kept:
  `measured`, `bound`, `atleast`, `guess`, `unknown`), and how many carry
  no estimate (a read `driver=kept`, or a server before unit E6);
- every VIOLATION: a `measured` or `bound` kept that the actual exceeds.
  The actual is what the statement kept after the rest of its read narrowed
  it, so it is at most what the read kept: it contradicts an estimate only
  by exceeding its upper end, never its lower end (the engine's own check,
  `Said::contradicted_by`, which a debug build runs on every query).  So an
  `atleast` kept (a lower end, no upper end) cannot be checked against it,
  and is not; a `guess` or `unknown` never is.  Exit
  status 1 when there is one, or when a line's `known=` disagrees with its
  atoms (a parse of something else); 0 otherwise;
- for guesses, the q-error max(est/actual, actual/est) of each `guess`
  kept that has an actual, and separately of the guess beside an `atleast`
  kept (median and maximum; both above 0), reported, never gated.  A guessed WORK has no actual: the engine does not report the rows
  a read walked, so only how many there are is printed.

`compare` prints what changed between two runs, read by read (matched by
query and read name): estimates and actuals that differ, reads only in one,
and the provenance counts of both.

Runs live outside the repository (`--runs-dir`, default
`docs/consortium-query-algebra/perf-runs/` of the workspace).
"""

import argparse
import json
import os
import statistics
import sys
import time
from collections import Counter
from pathlib import Path

import askl_perf as ap

DEFAULT_RUNS = os.environ.get(
    "ASKL_PERF_RUNS", str(ap.WORKSPACE / "docs" / "consortium-query-algebra" / "perf-runs"))
SETS = ("hot", "set40")
EXPLAIN_PATH = "/query?format=explain&sections=all"
KNOWN = ("measured", "bound", "atleast", "guess", "unknown")


# ---------------------------------------------------------------------------
# Parsing an explanation
# ---------------------------------------------------------------------------

def parse_size(atom: str):
    """An estimate's size as (lo, hi, guess), hi and guess None when not
    given: `n`, `l..h`, `..h`, `l..`, each with `~g` after it, `~g`, `?`.
    Raises ValueError on anything else."""
    known, _, guess = atom.partition("~")
    g = None
    if _:
        if not guess.isdigit():
            raise ValueError(f"size {atom!r}")
        g = int(guess)
    if known == "?":
        if g is not None:
            raise ValueError(f"size {atom!r}")
        return 0, None, None
    if known == "":
        if g is None:
            raise ValueError(f"size {atom!r}")
        return 0, None, g
    if ".." in known:
        lo, hi = known.split("..", 1)
        if (lo and not lo.isdigit()) or (hi and not hi.isdigit()) or not (lo or hi):
            raise ValueError(f"size {atom!r}")
        return int(lo or 0), (int(hi) if hi else None), g
    if not known.isdigit():
        raise ValueError(f"size {atom!r}")
    return int(known), int(known), g


def provenance(size) -> str:
    """How a size is known, from its atoms (the engine's `Provenance`):
    measured, bound (an upper end), atleast (a lower end above 0, no upper
    end), guess (only a guess), unknown (nothing)."""
    lo, hi, guess = size
    if hi is not None:
        return "measured" if hi == lo else "bound"
    if lo > 0:
        return "atleast"
    return "guess" if guess is not None else "unknown"


def parse_work(value: str):
    """`work=` as a list of (size, budget), one per arm."""
    out = []
    for atom in value.split(","):
        size, slash, budget = atom.rpartition("/")
        if not slash or not budget.isdigit():
            raise ValueError(f"work {atom!r}")
        out.append((parse_size(size), int(budget)))
    return out


def placed_reads(text: str) -> list:
    """Every placed read of an explanation (`Rk = read …`, `Sk = read …`), in
    order, as a dict: `read` (its name), `of`, `line`, and when the line
    carries an estimate `work`, `kept`, `known` (work's, kept's) and
    `actual`; `error` when the estimate does not parse."""
    reads = []
    for line in text.splitlines():
        name, sep, body = line.partition(" = read ")
        if not sep or not (name[:1] in "RS" and name[1:].isdigit()):
            continue
        head = body.rsplit(" : ", 1)[0]
        parts = head.split(" ")
        read = {"read": name, "of": parts[0], "line": line}
        attrs = dict(p.split("=", 1) for p in parts[1:] if "=" in p)
        if "kept" in attrs:
            try:
                read["work"] = parse_work(attrs["work"])
                read["kept"] = parse_size(attrs["kept"])
                work_known, kept_known = attrs["known"].split(",")
                read["known"] = [work_known, kept_known]
                if "actual" in attrs:
                    read["actual"] = int(attrs["actual"])
                said_work = max((provenance(s) for s, _ in read["work"]), key=KNOWN.index)
                if [said_work, provenance(read["kept"])] != read["known"]:
                    read["error"] = (f"known={attrs['known']} disagrees with the atoms "
                                     f"(work {said_work}, kept {provenance(read['kept'])})")
            except (KeyError, ValueError) as err:
                read["error"] = f"estimate does not parse: {err}"
        reads.append(read)
    return reads


def violation(read: dict):
    """Why a read's actual contradicts its kept estimate, or None: only a
    measured or bound kept can be contradicted, and only by an actual above
    its upper end."""
    if "kept" not in read or "actual" not in read:
        return None
    lo, hi, _ = read["kept"]
    if hi is not None and read["actual"] > hi:
        return f"kept={'..'.join(map(str, (lo, hi)))} ({provenance(read['kept'])}) actual={read['actual']}"
    return None


def q_error(read: dict, of: str = "guess"):
    """max(est/actual, actual/est) of the guess value of a kept whose
    provenance is `of` (`guess`, or `atleast` carrying a guess beside its
    lower end), with an actual, both above 0; None otherwise."""
    if "kept" not in read or "actual" not in read or provenance(read["kept"]) != of:
        return None
    guess, actual = read["kept"][2], read["actual"]
    if guess is None or guess <= 0 or actual <= 0:
        return None
    return max(guess / actual, actual / guess)


def summary(rows: list) -> dict:
    """The counts `record` prints and `compare` puts side by side."""
    with_estimate = [r for r in rows if "known" in r]
    return {
        "reads": len(rows),
        "no_estimate": len(rows) - len(with_estimate),
        "work": dict(Counter(r["known"][0] for r in with_estimate)),
        "kept": dict(Counter(r["known"][1] for r in with_estimate)),
        "with_actual": sum(1 for r in with_estimate if "actual" in r),
        "guessed_work": sum(1 for r in with_estimate for s, _ in r["work"]
                            if provenance(s) in ("guess", "atleast") and s[2] is not None),
    }


def report(rows: list) -> int:
    """Print the counts, the violations and the guesses' q-error of `rows`;
    the exit status (1 on a violation or a malformed estimate)."""
    s = summary(rows)
    print(f"{s['reads']} placed reads, {s['no_estimate']} without an estimate, "
          f"{s['with_actual']} with an actual")
    for quantity in ("work", "kept"):
        counts = ", ".join(f"{k} {s[quantity].get(k, 0)}" for k in KNOWN)
        print(f"  {quantity}: {counts}")
    if rows and s["no_estimate"] == len(rows):
        print("  no read carries an estimate (a server before unit E6?)")
    bad = [r for r in rows if r.get("error")]
    for r in bad:
        print(f"MALFORMED {r['query_name']} {r['read']}: {r['error']}\n    {r['line']}")
    violations = [(r, violation(r)) for r in rows if violation(r)]
    print(f"violations (measured or bound kept exceeded): {len(violations)}")
    for r, why in violations:
        print(f"VIOLATION {r['query_name']} {r['read']}: {why}\n    {r['query']}\n    {r['line']}")
    for of in ("guess", "atleast"):
        q = [x for x in (q_error(r, of) for r in rows) if x is not None]
        title = "guessed kept" if of == "guess" else "guess beside an atleast kept"
        if q:
            print(f"{title} q-error (not gated): n={len(q)} median={statistics.median(q):.3g} "
                  f"max={max(q):.3g}")
        else:
            print(f"{title} q-error (not gated): none with an actual")
    print(f"guessed work: {s['guessed_work']} arms, no actual (rows walked are not reported)")
    return 1 if violations or bad else 0


# ---------------------------------------------------------------------------
# record
# ---------------------------------------------------------------------------

def explain(server: str, text: str):
    """(status, explanation text, seconds); a client-side failure is status
    0 with the error as its text."""
    start = time.monotonic()
    try:
        status, body, secs = ap.http(server, "POST", EXPLAIN_PATH, text.encode())
        return status, body.decode(errors="replace"), secs
    except Exception as err:  # noqa: BLE001 - recorded, not fatal
        return 0, f"client error: {type(err).__name__}: {err}", time.monotonic() - start


def cmd_record(args) -> int:
    run_dir = Path(args.runs_dir) / args.label
    if (run_dir / "run.json").exists():
        print(f"{run_dir} already holds a run; pick another label", file=sys.stderr)
        return 2
    (run_dir / "explain").mkdir(parents=True, exist_ok=True)
    server = ap.server_identity(args)
    ap.set_http_timeout(ap.client_timeout_s(server.get("settings")))
    meta = {"label": args.label, "started": ap.utc_now(), "server": server,
            "index": ap.index_identity(args), "pause_s": args.pause, "queries": []}
    rows = []
    first = True
    for set_name in args.sets.split(","):
        for n, query in enumerate(ap.read_queries(set_name)):
            if not first and args.pause > 0:
                time.sleep(args.pause)
            first = False
            name = f"{Path(set_name).stem}-{n:02d}"
            status, text, secs = explain(args.server, ap.full_query(args.project, query))
            (run_dir / "explain" / f"{name}.txt").write_text(text)
            reads = placed_reads(text) if status == 200 else []
            for r in reads:
                r.update(query_name=name, query=query)
            rows.extend(reads)
            meta["queries"].append({"name": name, "query": query, "status": status,
                                    "seconds": round(secs, 4), "reads": len(reads)})
            print(f"{secs:7.3f}s  {status}  {name}  {len(reads):3d} reads  {query}", flush=True)
    meta["finished"] = ap.utc_now()
    meta["summary"] = summary(rows)
    with open(run_dir / "reads.jsonl", "w") as out:
        for r in rows:
            out.write(json.dumps(record_line(r)) + "\n")
    (run_dir / "run.json").write_text(json.dumps(meta, indent=1) + "\n")
    failed = [q["name"] for q in meta["queries"] if q["status"] != 200]
    print(f"recorded {len(meta['queries'])} queries into {run_dir}"
          + (f"; not answered: {', '.join(failed)}" if failed else ""))
    return report(rows)


def record_line(r: dict) -> dict:
    """One line of `reads.jsonl`: the query, the read and its estimate and
    actual as printed, with their provenance."""
    attrs = dict(p.split("=", 1) for p in r["line"].rsplit(" : ", 1)[0].split(" ") if "=" in p)
    return {"query_name": r["query_name"], "query": r["query"], "read": r["read"], "of": r["of"],
            "work_known": (r.get("known") or [None, None])[0],
            "kept_known": (r.get("known") or [None, None])[1],
            "work": attrs.get("work"), "kept": attrs.get("kept"), "actual": r.get("actual"),
            "error": r.get("error"), "line": r["line"]}


# ---------------------------------------------------------------------------
# compare
# ---------------------------------------------------------------------------

def load_rows(runs_dir: str, label: str) -> list:
    """The reads of a run, re-parsed from their lines (so the check is this
    script's, whatever version recorded them)."""
    rows = []
    with open(Path(runs_dir) / label / "reads.jsonl") as f:
        for line in f:
            saved = json.loads(line)
            parsed = placed_reads(saved["line"])
            read = parsed[0] if parsed else {"read": saved["read"], "line": saved["line"]}
            read.update(query_name=saved["query_name"], query=saved["query"])
            rows.append(read)
    return rows


def said(r: dict) -> str:
    """A read's estimate and actual as printed, for a diff."""
    attrs = dict(p.split("=", 1) for p in r["line"].rsplit(" : ", 1)[0].split(" ") if "=" in p)
    return " ".join(f"{k}={attrs[k]}" for k in ("work", "kept", "known", "actual") if k in attrs) or "-"


def cmd_compare(args) -> int:
    a, b = load_rows(args.runs_dir, args.a), load_rows(args.runs_dir, args.b)
    key = lambda r: (r["query_name"], r["read"])  # noqa: E731
    ka, kb = {key(r): r for r in a}, {key(r): r for r in b}
    changed = 0
    for k in sorted(set(ka) | set(kb)):
        ra, rb = ka.get(k), kb.get(k)
        if ra is None or rb is None:
            changed += 1
            only = args.b if ra is None else args.a
            print(f"{k[0]} {k[1]}: only in {only}: {(rb or ra)['line']}")
        elif said(ra) != said(rb) or ra["of"] != rb["of"]:
            changed += 1
            print(f"{k[0]} {k[1]}:\n  {args.a}: {ra['line']}\n  {args.b}: {rb['line']}")
    print(f"{changed} reads differ of {len(set(ka) | set(kb))}")
    for label, rows in ((args.a, a), (args.b, b)):
        s = summary(rows)
        print(f"{label}: {s['reads']} reads, no estimate {s['no_estimate']}, "
              f"work {s['work']}, kept {s['kept']}, "
              f"violations {sum(1 for r in rows if violation(r))}")
    return 0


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
                     help="comma-separated corpus files, or paths to query files "
                          "(a name with a `/`; default %(default)s)")
    rec.add_argument("--pause", type=float, default=0.0,
                     help="seconds to wait between two queries (default %(default)s)")
    cmp_ = sub.add_parser("compare", help="compare two runs")
    cmp_.add_argument("a")
    cmp_.add_argument("b")
    args = parser.parse_args()
    ap.use_common_args(args)
    return cmd_record(args) if args.cmd == "record" else cmd_compare(args)


if __name__ == "__main__":
    sys.exit(main())
