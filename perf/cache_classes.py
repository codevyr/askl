#!/usr/bin/env python3
"""The hot batch under an ephemeral chain: what the SQL result cache shares,
counted by cache key class.

    cache_classes.py run <label> [--runs-dir DIR]
    cache_classes.py report <label> [--runs-dir DIR]
    cache_classes.py answers <label> [--runs-dir DIR]

A request has an ephemeral chain when one of its top-level statements
materialises a layer (`search`, `loc`, `layer { }`): the layers a statement
materialises are pushed onto the request's chain once that statement's tree
is done (`askld/src/statement/mod.rs`, Phase M, `push_materialisation`), and
every later read of the request sees them.  A read then takes the cache's
chain-aware branches (`Index::cached_load_partitioned`): with an empty chain
a partitioned read issues its `persistent` half only (keyed on the root
layers); with a chain it issues the `persistent` half and an `ephemeral`
half (keyed on roots and chain), or one `combined` read (keyed on roots and
chain) when its filter is chain-dependent.  `plain` reads (`cached_load`)
are keyed on their SQL and binds, which hold the visible layers when the
read has any.

`run` sends the 33 queries of `corpus/hot.txt` (or of `--set`: unit A5 ran
`compiled`, whose cores the compiled core's switch reads) to a server whose result
cache is ON and whose SQL trace log is on (`compose.cache-classes.yaml`),
in one server session, in five passes:

  plain-1    each query as it is (`project("<p>") <query>`)
  plain-2    the same again
  chained-1  each query under a chain: `search("<MISS>") where project("<p>")`, a
             newline, then the query.  The search matches nothing in the
             index, so it adds no row to the answer, but it materialises its
             layer (empty) and the query that follows is a statement of its
             own, read under that layer's chain.
  chained-2  the same again
  giver      the chain giver alone, once: its own statements, to subtract

and reads every request's statements from the server's log.  The answers of
plain-2 and chained-2 are compared (nodes, edges, containment; warnings
listed apart, places in the request text left out).  Everything is written under `<runs-dir>/<label>/cache/`:
`blocks.jsonl` (every request's trace block) and `run.json`.

`answers` sends each query once more as it is and under the chain and
compares the two answers again (all but the warnings, with the places in the
request text left out: the chained request has one more line).

`report` prints, per pass and per class (`plain`, `combined`, `persistent`,
`ephemeral`, and the uncached paths), the statements, hits and misses, and
which read shapes of the chained passes never share a cache key with the
plain passes.
"""

import argparse
import datetime
import json
import os
import sys
import time
from pathlib import Path

import answers
import askl_perf as ap

DEFAULT_RUNS = answers.DEFAULT_RUNS
# A literal that no kernel source holds: the search finds nothing.
MISS = "zqxjvkwq"
PASSES = ("plain-1", "plain-2", "chained-1", "chained-2")
CLASSES = ("plain", "combined", "persistent", "ephemeral", "direct_load", "fetch_more",
           "layer_populate")


def giver(project: str) -> str:
    # A test beside a source takes `where` (the language since unit L2b).
    return f'search("{MISS}") where project("{project}")'


def chained(project: str, query: str) -> str:
    return giver(project) + "\n" + ap.full_query(project, query)


def log_mark() -> str:
    t = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(seconds=2)
    return t.strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def blocks_after(compose_dir: str, since: str, after_request: int, texts: list) -> list:
    """The trace blocks of the requests sent since `since`, numbered above
    `after_request`, one per text, in order; waits for the log to catch up."""
    deadline = time.monotonic() + 30
    while True:
        blocks, losses = ap.trace_scan(ap.server_log_since(compose_dir, since))
        got = [b for b in blocks
               if b["head"]["request"] > after_request and b["head"]["endpoint"] == "/query"]
        got.sort(key=lambda b: b["head"]["request"])
        if len(got) >= len(texts) and not losses:
            got = got[:len(texts)]
            said = [b["head"]["text"] for b in got]
            if said != texts:
                raise RuntimeError("the log's requests are not the ones sent (another client?)")
            return got
        if time.monotonic() > deadline:
            if losses:
                raise RuntimeError(f"trace lines were lost in the server log "
                                   f"({'; '.join(losses)}): {ap.LOSS_HINT}")
            raise RuntimeError(f"{len(got)} of {len(texts)} trace blocks in the log: is the "
                               f"server running with compose.cache-classes.yaml?")
        time.sleep(1)


def send(args, texts: list, last_request: int):
    """Send `texts` one after the other; (answers, their trace blocks)."""
    since = log_mark()
    out = []
    for text in texts:
        status, body, secs = ap.post_query(args.server, text)
        out.append({"text": text, "status": status, "secs": round(secs, 4),
                    "answer": answers.parse_answer(status, body)})
        print(f"  {secs:7.3f}s {status} {text.splitlines()[-1][:90]}", flush=True)
    return out, blocks_after(args.compose_dir, since, last_request, texts)


def cache_is_on(args) -> bool:
    """Whether the server's result cache answers a repeated request."""
    text = ap.full_query(args.project, '"vfs_read"')
    since = log_mark()
    ap.post_query(args.server, text)
    ap.post_query(args.server, text)
    blocks = [b for b in ap.trace_blocks(ap.server_log_since(args.compose_dir, since))
              if b["head"]["text"] == text]
    if len(blocks) < 2:
        raise RuntimeError("no trace blocks: is ASKL_SQL_TRACE_LOG on?")
    return any(s.get("outcome") == "hit" for s in blocks[-1]["statements"])


def without_positions(value):
    """The answer without what names a place in the request text: a node's
    `query_statements` (spans and text of the statements that selected it),
    and a warning's `location`, `line_col` and `line`.  The chained request
    has one more line, so every such place moves."""
    if isinstance(value, dict):
        return {k: without_positions(v) for k, v in value.items()
                if k not in ("query_statements", "location", "line_col", "line")}
    if isinstance(value, list):
        return [without_positions(v) for v in value]
    return value


def same_answer(a, b) -> dict:
    """Whether two answers are the same but for the places in the request
    text, and the warnings (by message) each has that the other has not."""
    if "http_status" in a or "http_status" in b:
        return {"same": a == b, "warnings_only_plain": [], "warnings_only_chained": []}
    a, b = without_positions(a), without_positions(b)
    keys = sorted((set(a) | set(b)) - {"warnings"})
    same = all(answers.canonical(a.get(k)) == answers.canonical(b.get(k)) for k in keys)
    wa = {w["message"] for w in a.get("warnings") or []}
    wb = {w["message"] for w in b.get("warnings") or []}
    return {"same": same, "warnings_only_plain": sorted(wa - wb),
            "warnings_only_chained": sorted(wb - wa)}


def cmd_run(args) -> int:
    run_dir = Path(args.runs_dir) / args.label / "cache"
    if (run_dir / "run.json").exists():
        print(f"{run_dir} already holds a run; pick another label", file=sys.stderr)
        return 2
    run_dir.mkdir(parents=True, exist_ok=True)
    if not cache_is_on(args):
        print("the server's result cache did not answer a repeated request: it is off "
              "(run with compose.cache-classes.yaml)", file=sys.stderr)
        return 2
    queries = ap.read_queries(args.set)
    meta = {"label": args.label, "started": ap.utc_now(), "server": ap.server_identity(args),
            "index": ap.index_identity(args), "miss": MISS, "queries": queries, "passes": {}}
    last = max((b["head"]["request"] for b in ap.trace_blocks(
        ap.server_log_since(args.compose_dir, meta["server"].get("container_started", "0")))),
        default=-1)
    texts = {"plain": [ap.full_query(args.project, q) for q in queries],
             "chained": [chained(args.project, q) for q in queries]}
    results = {}
    with open(run_dir / "blocks.jsonl", "w") as sink:
        for name in PASSES + ("giver",):
            print(name, flush=True)
            sent = [giver(args.project)] if name == "giver" else texts[name.split("-")[0]]
            got, blocks = send(args, sent, last)
            last = blocks[-1]["head"]["request"]
            results[name] = got
            for b in blocks:
                sink.write(json.dumps({"pass": name, **b}) + "\n")
            meta["passes"][name] = [{"text": g["text"], "status": g["status"], "secs": g["secs"],
                                     "request": b["head"]["request"]}
                                    for g, b in zip(got, blocks)]
    meta["answers"] = [{"query": q, **same_answer(p["answer"], c["answer"])}
                       for q, p, c in zip(queries, results["plain-2"], results["chained-2"])]
    meta["finished"] = ap.utc_now()
    (run_dir / "run.json").write_text(json.dumps(meta, indent=1) + "\n")
    print(f"recorded into {run_dir}")
    return report(run_dir)


def cmd_answers(args) -> int:
    """Send every query as it is and under the chain once more and compare
    the answers again (into run.json): for a run made before the comparison
    left the places in the request text out."""
    run_dir = Path(args.runs_dir) / args.label / "cache"
    meta = json.loads((run_dir / "run.json").read_text())
    out = []
    for q in meta["queries"]:
        sa, ba, _ = ap.post_query(args.server, ap.full_query(args.project, q))
        sb, bb, _ = ap.post_query(args.server, chained(args.project, q))
        out.append({"query": q, **same_answer(answers.parse_answer(sa, ba),
                                              answers.parse_answer(sb, bb))})
    meta["answers"] = out
    meta["answers_compared"] = ap.utc_now()
    (run_dir / "run.json").write_text(json.dumps(meta, indent=1) + "\n")
    return report(run_dir)


def class_of(stmt: dict) -> str:
    return stmt["branch"] if stmt["path"] == "cached_read" else stmt["path"]


def key_of(stmt: dict) -> str:
    return stmt["sql"] + "\0" + json.dumps(stmt["binds"], sort_keys=True)


def report(run_dir: Path) -> int:
    meta = json.loads((run_dir / "run.json").read_text())
    by_pass = {}
    for line in (run_dir / "blocks.jsonl").read_text().splitlines():
        b = json.loads(line)
        by_pass.setdefault(b["pass"], []).append(b)

    def counts(blocks):
        out = {c: {"statements": 0, "hits": 0, "misses": 0} for c in CLASSES}
        for b in blocks:
            for s in b["statements"]:
                c = out[class_of(s)]
                c["statements"] += 1
                if s["path"] == "cached_read":
                    c["hits" if s["outcome"] == "hit" else "misses"] += 1
        return out

    table = {p: counts(by_pass.get(p, [])) for p in PASSES + ("giver",)}
    print(f"\n{run_dir}: {len(meta['queries'])} queries, chain giver {giver('<p>')!r}")
    print(f"{'class':15} " + " ".join(f"{p:>22}" for p in PASSES + ("giver",)))
    print(f"{'':15} " + " ".join(f"{'stmts/hits/misses':>22}" for _ in PASSES + ("giver",)))
    for c in CLASSES:
        row = [table[p][c] for p in PASSES + ("giver",)]
        if not any(r["statements"] for r in row):
            continue
        cells = [f"{r['statements']}/{r['hits']}/{r['misses']}" if c in CLASSES[:4]
                 else f"{r['statements']}/-/-" for r in row]
        print(f"{c:15} " + " ".join(f"{x:>22}" for x in cells))
    totals = {p: sum(v["statements"] for v in table[p].values()) for p in table}
    print(f"{'total':15} " + " ".join(f"{totals[p]:>22}" for p in PASSES + ("giver",)))

    # Sharing: which chained statements could have been served by a plain
    # pass's entry (same SQL and binds), per class and per shape.
    plain_keys = {key_of(s) for p in ("plain-1", "plain-2") for b in by_pass.get(p, [])
                  for s in b["statements"]}
    giver_keys = {key_of(s) for b in by_pass.get("giver", []) for s in b["statements"]}
    shapes = {}
    shared_by_class = {c: [0, 0] for c in CLASSES}
    for b in by_pass.get("chained-1", []):
        for s in b["statements"]:
            k = key_of(s)
            if k in giver_keys:
                continue  # the chain giver's own statements
            shape = ap.sha16(s["sql"])
            e = shapes.setdefault(shape, {"class": set(), "statements": 0, "shared": 0,
                                          "example": b["head"]["text"].splitlines()[-1],
                                          "head": s["sql"][:70]})
            e["class"].add(class_of(s))
            e["statements"] += 1
            shared = k in plain_keys
            e["shared"] += shared
            shared_by_class[class_of(s)][0] += 1
            shared_by_class[class_of(s)][1] += shared
    print("\nchained-1 without the chain giver's own statements: statements whose key a "
          "plain pass also used")
    for c, (n, shared) in shared_by_class.items():
        if n:
            print(f"  {c:15} {shared:5} of {n:5}")
    lost = {s: e for s, e in shapes.items() if e["shared"] == 0}
    print(f"\nread shapes of chained-1 ({len(shapes)}) that share NO key with the plain "
          f"passes: {len(lost)}")
    for s, e in sorted(lost.items(), key=lambda kv: -kv[1]["statements"]):
        print(f"  {s} {'/'.join(sorted(e['class'])):22} x{e['statements']:<4} {e['head']!r} "
              f"e.g. {e['example']}")
    kept = {s: e for s, e in shapes.items() if e["shared"]}
    print(f"read shapes that share some key: {len(kept)}")
    for s, e in sorted(kept.items(), key=lambda kv: -kv[1]["statements"]):
        print(f"  {s} {'/'.join(sorted(e['class'])):22} {e['shared']}/{e['statements']} "
              f"{e['head']!r}")

    differ = [a for a in meta["answers"] if not a["same"]]
    print(f"\nanswers plain-2 vs chained-2 (all but warnings, places in the request text "
          f"left out): {len(meta['answers']) - len(differ)} the same, {len(differ)} differ: "
          f"{[a['query'] for a in differ]}")
    extra = {w for a in meta["answers"] for w in a["warnings_only_chained"]}
    if extra:
        print(f"warnings only under the chain: {sorted(extra)[:5]}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_common_args(parser)
    parser.add_argument("cmd", choices=("run", "report", "answers"))
    parser.add_argument("label")
    parser.add_argument("--runs-dir", default=DEFAULT_RUNS)
    parser.add_argument("--set", default="hot",
                        help="run: the corpus file, or a path to a query file (default %(default)s)")
    args = parser.parse_args()
    ap.use_common_args(args)
    if args.cmd == "run":
        return cmd_run(args)
    if args.cmd == "answers":
        return cmd_answers(args)
    return report(Path(args.runs_dir) / args.label / "cache")


if __name__ == "__main__":
    sys.exit(main())
