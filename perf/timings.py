#!/usr/bin/env python3
"""The statements of a query by the time they took, warm.

    timings.py query '<query>' [--top N]     one query
    timings.py set <name> [--top N]          each query of corpus/<name>.txt

Each query is sent as `project("<project>") <query>` three times in a row,
as `answers.py` does, and the third (warm) request's statements are read
from the server's SQL trace log (the server must run with
`ASKL_SQL_TRACE_LOG=1`: `compose.sql-trace.yaml`), by the request number
the server sends back with it.  They are printed slowest first: the time
the engine waited for each (`time_us` in the log), the rows it returned
against its limit, its cut mark, its path, its cache branch and whether the
result cache answered it, its shape (the hash of its text, as the golden
files and `plans.py` name it) and the label `plans.py` gives the shape.
The first line of a query says the request's wall time (`elapsed_ms`, the
server's measure) and what its statements took summed: they run
concurrently, so the sum is more than the wall time when they overlap.

A time is one request on a shared machine, not a benchmark; the plan of a
slow statement is the next question (`plans.py check --save`, then its
saved statements explained, or `EXPLAIN (ANALYZE, BUFFERS)` by hand with the
binds the log holds).
"""

import argparse
import sys

import askl_perf as ap
import plans


def by_time(block: dict) -> list:
    """The statements of a trace block, slowest first (ties in the order
    they were issued; a statement without a time last), each with its shape
    and the label `plans.shape_label` gives it."""
    rows = [{**stmt, "shape": ap.sha16(stmt["sql"]), "label": plans.shape_label(stmt)}
            for stmt in block["statements"]]
    return sorted(rows, key=lambda r: (r.get("time_us") is None, -(r.get("time_us") or 0),
                                       r["seq"]))


def millis(us) -> str:
    return "?" if us is None else f"{us // 1000}.{us % 1000:03d}"


def report(block: dict, top: int = 0) -> str:
    """The block as text: a head line with the request's wall time, its
    statement count and their summed time, then one line per statement by
    time (`top` of them when it is not 0)."""
    rows = by_time(block)
    summed = sum(r.get("time_us") or 0 for r in rows)
    head = block["head"]
    out = [f"request {head['request']}: {head['elapsed_ms']:.1f} ms wall, "
           f"{len(rows)} statements, {millis(summed)} ms summed (they may overlap)",
           f"{'ms':>10}  {'rows':>6}  {'limit':>6}  {'cut':<9}  {'path':<14}  "
           f"{'cache':<16}  {'shape':<16}  label"]
    shown = rows[:top] if top else rows
    for r in shown:
        cache = " ".join(x for x in (r.get("branch"), r.get("outcome")) if x) or "-"
        out.append(f"{millis(r.get('time_us')):>10}  "
                   f"{'-' if r.get('rows') is None else r['rows']:>6}  "
                   f"{'-' if r.get('limit') is None else r['limit']:>6}  "
                   f"{r.get('cut') or '-':<9}  {r['path']:<14}  {cache:<16}  "
                   f"{r['shape']:<16}  {r['label']}")
    if len(shown) < len(rows):
        out.append(f"{'':>10}  ... {len(rows) - len(shown)} more")
    return "\n".join(out) + "\n"


def run(args, queries: list) -> int:
    """Send each query warm and print its statements by time.  Exit status
    1 when a query could not be traced (its error is printed), else 0."""
    failed = 0
    for query in queries:
        text = ap.full_query(args.project, query)
        print(text, flush=True)
        try:
            _, block, _ = plans.traced_block(args, {"kind": "query", "query": query})
        except Exception as err:  # noqa: BLE001 - reported per query
            failed += 1
            print(f"! {err}\n", flush=True)
            continue
        print(report(block, args.top), flush=True)
    return 1 if failed else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_common_args(parser)
    parser.add_argument("--top", type=int, default=None,
                        help="print only the N slowest statements of each query "
                             "(default: all for `query`, 10 for `set`)")
    sub = parser.add_subparsers(dest="cmd", required=True)
    one = sub.add_parser("query", help="one query")
    one.add_argument("query")
    many = sub.add_parser("set", help="each query of corpus/<name>.txt")
    many.add_argument("name")
    args = parser.parse_args()
    ap.use_common_args(args)
    if args.cmd == "query":
        args.top = args.top or 0
        return run(args, [args.query])
    args.top = 10 if args.top is None else args.top
    return run(args, ap.read_queries(args.name))


if __name__ == "__main__":
    sys.exit(main())
