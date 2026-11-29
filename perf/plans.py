#!/usr/bin/env python3
"""The kernel plan corpus: the plans Postgres chooses for the engine's reads
on anchors both sides of each budget, checked against stable facts.

    plans.py record [--anchors a,b] [--save LABEL]   write plans.expected.json
    plans.py check  [--anchors a,b] [--save LABEL]   compare with it

For every anchor of `corpus/anchors.txt` the tool sends the anchor's request
to the server three times, cuts the third request's statements out of the
server's log (the server must run with `ASKL_SQL_TRACE_LOG=1`, see
`compose.sql-trace.yaml`), and runs `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)`
three times on each READ statement with its binds, keeping the third (warm)
plan.  A read shape is named by the hash of its SQL text (as
`askld/src/golden.rs` names it).  Per (anchor, shape) it notes these facts,
which do not move with costs or timings:

  driver    the scan the plan is driven by: its leftmost leaf (for a CTE
            scan, the CTE's own leftmost leaf as well)
  scans     every scan node: kind, index, relation
  ctes      the CTEs evaluated as their own plan (the MATERIALIZED fences)
  blocking  a node that consumes its whole input (Sort, hashed or plain
            Aggregate, hashed SetOp; Hash or Materialize of a large input)
            under a Limit, with at least LARGE_ROWS input rows
  heap      an Index Only Scan whose heap fetches exceed HEAP_FETCHES_OK
            (max of 100 and 1% of its rows): the visibility map is stale

`record` writes them to `plans.expected.json`; a violation of the last two
seen at record time is written down as a KNOWN violation.  `check` reports
every fact that changed, every shape that appeared or disappeared, every
violation that is new (exit 1) and every known one that went away.  The
third run's execution time is printed and never compared.

    plans.py generic-record [--anchors a,b] [--save LABEL]   write plans.generic.expected.json
    plans.py generic-check  [--anchors a,b] [--save LABEL]   compare with it

The generic modes explain the same statements with the same binds under the
session's default (as `check` does), then under `SET LOCAL plan_cache_mode
= force_custom_plan` (the control: the two must agree), and in a session of
its own under `force_generic_plan` (the plan a cached prepared statement can
fall to), note which facts of the custom and generic plans differ, and run
the statement AUTO_RUNS times under `auto` to read from
`pg_prepared_statements` whether Postgres would in fact switch to the
generic plan.  `generic-check` fails on a changed generic fact, a changed
`differs` or `auto_switches`, a new or gone shape, or a control mismatch;
where the custom plan moved from `plans.expected.json` it says so (DRIFT)
and leaves that to `check`.

Safety, enforced here: only statements whose trace path is a read
(`cached_read`, `direct_load`, `fetch_more`) and whose text is a single
SELECT / WITH ... SELECT without a writing keyword are explained; every psql
session is `BEGIN READ ONLY` ... `ROLLBACK` with `statement_timeout` 30 s.
The PREPARE / SET LOCAL / EXECUTE wrapper is made by the tool, never taken
from the log.
"""

import argparse
import datetime
import json
import sys
import time
from pathlib import Path

import askl_perf as ap

EXPECTED = ap.HERE / "plans.expected.json"
DEFAULT_SAVE_ROOT = str(ap.WORKSPACE / "docs" / "consortium-query-algebra" / "perf-runs")

READ_PATHS = {"cached_read", "direct_load", "fetch_more"}
WRITING_WORDS = {
    "INSERT", "UPDATE", "DELETE", "MERGE", "TRUNCATE", "CREATE", "DROP", "ALTER", "GRANT",
    "REVOKE", "COPY", "CALL", "DO", "LOCK", "VACUUM", "ANALYZE", "REFRESH", "NOTIFY", "LISTEN",
    "SET", "RESET", "COMMIT", "ROLLBACK", "BEGIN", "PREPARE", "EXECUTE", "DEALLOCATE",
    "DISCARD", "COMMENT", "SECURITY", "REINDEX", "CLUSTER", "IMPORT", "SAVEPOINT", "RELEASE",
}
LARGE_ROWS = 10_000
HEAP_FETCH_FLOOR = 100
HEAP_FETCH_SHARE = 0.01
SLOW_MS = 500.0
PER_SHAPE = 5

# ---------------------------------------------------------------------------
# Anchors
# ---------------------------------------------------------------------------


def read_anchors() -> list:
    """`corpus/anchors.txt`: `name | kind | query | what it covers`."""
    out = []
    for line in (ap.CORPUS / "anchors.txt").read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        name, kind, query, covers = [p.strip() for p in line.split(" | ", 3)]
        out.append({"name": name, "kind": kind, "query": query, "covers": covers})
    return out


def fetch_more_path(kind: str, answer: dict):
    """The "load more" request a client would send for this answer, or None
    when the answer offers none."""
    if kind == "refs-more":
        ids = sorted(answer.get("edges_truncated") or [], key=int)
        return f"/v1/symbol/{ids[0]}/references?limit=50" if ids else None
    if kind == "instances-more":
        ids = sorted((n["id"] for n in answer.get("nodes") or [] if n.get("instances_truncated")),
                     key=int)
        return f"/v1/symbol/{ids[0]}/instances?limit=50" if ids else None
    if kind == "occurrences-more":
        edges = sorted((e for e in answer.get("edges") or [] if e.get("occurrence_count", 0) > 1),
                       key=lambda e: (-e["occurrence_count"], int(e["from"]), int(e["to"])))
        return (f"/v1/edge/{edges[0]['from']}/{edges[0]['to']}/occurrences?limit=50"
                if edges else None)
    raise ValueError(f"unknown anchor kind {kind!r}")


ENDPOINT_OF = {
    "refs-more": "/v1/symbol/{symbol_id}/references",
    "instances-more": "/v1/symbol/{symbol_id}/instances",
    "occurrences-more": "/v1/edge/{from_symbol}/{to_symbol}/occurrences",
}


def log_since() -> str:
    # One second of slack against the log's clock resolution.
    t = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(seconds=1)
    return t.strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def traced_statements(args, anchor: dict):
    """(request text, statements of its third run, warm seconds)."""
    text = ap.full_query(args.project, anchor["query"])
    endpoint = "/query"
    for run in (1, 2, 3):
        if run == 3 and anchor["kind"] == "query":
            since = log_since()
        status, body, secs = ap.post_query(args.server, text)
        if status != 200:
            raise RuntimeError(f"HTTP {status}: {body[:200]!r}")
    if anchor["kind"] != "query":
        path = fetch_more_path(anchor["kind"], json.loads(body))
        if path is None:
            return None, [], 0.0
        endpoint, text = ENDPOINT_OF[anchor["kind"]], path
        for run in (1, 2, 3):
            if run == 3:
                since = log_since()
            status, body, secs = ap.http(args.server, "GET", path)
            if status != 200:
                raise RuntimeError(f"GET {path}: HTTP {status}: {body[:200]!r}")
    block = ap.traced_request(args.compose_dir, since, endpoint, text)
    return text, block["statements"], secs


# ---------------------------------------------------------------------------
# The read-only gate
# ---------------------------------------------------------------------------


def words_outside_quotes(sql: str):
    """The bare words of `sql`, skipping '...' literals and "..." names."""
    word, quote = [], None
    for ch in sql + " ":
        if quote:
            if ch == quote:
                quote = None
            continue
        if ch in ("'", '"'):
            quote = ch
        if ch.isalnum() or ch == "_":
            word.append(ch)
            continue
        if word:
            yield "".join(word)
            word = []
        if ch == ";":
            yield ";"


def refuse_reason(stmt: dict):
    """Why this statement must not be run by EXPLAIN ANALYZE, or None."""
    if stmt.get("path") not in READ_PATHS:
        return f"path {stmt.get('path')} is not a read"
    words = [w.upper() for w in words_outside_quotes(stmt["sql"])]
    if not words or words[0] not in ("SELECT", "WITH"):
        return "not a SELECT"
    if ";" in words:
        return "more than one statement"
    writing = sorted(set(words) & WRITING_WORDS)
    if writing:
        return f"writing keyword {writing[0]}"
    for b in stmt["binds"]:
        if b["type"].startswith("oid:") or b["value"].startswith("<bytes:"):
            return f"a bind of type {b['type']} cannot be written as a literal"
        if any(not (c.isalnum() or c in "_[]. ") for c in b["type"]):
            return f"odd bind type {b['type']!r}"
    return None


PLAN_CACHE_MODES = ("auto", "force_custom_plan", "force_generic_plan")


def prepared(stmt: dict, name: str):
    """(PREPARE, EXECUTE) of a gated read under the prepared name `name`:
    the wrapper is made here, only the statement's text comes from the log."""
    reason = refuse_reason(stmt)
    if reason:
        raise RuntimeError(f"refused: {reason}")  # never reached: callers filter first
    if not name.isidentifier():
        raise ValueError(f"odd prepared name {name!r}")
    types = ", ".join(b["type"] for b in stmt["binds"])
    values = ", ".join(f"CAST({b['value']} AS {b['type']})" for b in stmt["binds"])
    prepare = f"PREPARE {name}({types}) AS {stmt['sql']};" if types else \
        f"PREPARE {name} AS {stmt['sql']};"
    execute = f"EXECUTE {name}({values})" if values else f"EXECUTE {name}"
    return prepare, execute


def explain_three_times(compose_dir: str, stmt: dict, plan_cache_mode: str = None) -> dict:
    """The third of three `EXPLAIN (ANALYZE, BUFFERS)` runs of the prepared
    statement, under `plan_cache_mode` when given (`SET LOCAL`, so it ends
    with the transaction).  Without it, three executions of a fresh
    prepared statement are custom plans under the server's default `auto`."""
    return explain_in_modes(compose_dir, stmt, (plan_cache_mode,))[0]


def explain_in_modes(compose_dir: str, stmt: dict, modes) -> list:
    """For each of `modes` in turn, in ONE session and on one prepared
    statement: `SET LOCAL plan_cache_mode` (None: the session's default) and
    three `EXPLAIN (ANALYZE, BUFFERS)` runs; the third run's plan of each."""
    prepare, execute = prepared(stmt, "n5_read")
    body = [prepare]
    for i, mode in enumerate(modes):
        if mode is not None:
            if mode not in PLAN_CACHE_MODES:
                raise ValueError(f"unknown plan_cache_mode {mode!r}")
            body.append(f"SET LOCAL plan_cache_mode = {mode};")
        for run in (1, 2, 3):
            body.append(f"\\echo N5-RUN {i}.{run}")
            body.append(f"EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {execute};")
    text = ap.psql_session(compose_dir, "\n".join(body))
    out = []
    for i in range(len(modes)):
        third = text.split(f"N5-RUN {i}.3", 1)[1].split(f"N5-RUN {i + 1}.1", 1)[0]
        out.append(json.loads(third)[0])
    return out


AUTO_RUNS = 7


def auto_choice(compose_dir: str, stmt: dict) -> dict:
    """What Postgres does under `plan_cache_mode = auto` with this statement
    prepared once and executed AUTO_RUNS times with the same binds, as a
    pooled connection would (its result rows discarded): how many of the
    executions ran a generic plan and how many a custom one, from
    `pg_prepared_statements`.  After five custom plans Postgres compares the
    generic plan's estimated cost with the custom plans' average and keeps
    the generic one when it is not dearer."""
    prepare, execute = prepared(stmt, "n6_auto")
    body = [prepare, "SET LOCAL plan_cache_mode = auto;", "\\o /dev/null"]
    body += [f"{execute};"] * AUTO_RUNS
    body += ["\\o", "\\echo N6-AUTO",
             "SELECT generic_plans, custom_plans FROM pg_prepared_statements "
             "WHERE name = 'n6_auto';"]
    text = ap.psql_session(compose_dir, "\n".join(body))
    generic, custom = text.split("N6-AUTO", 1)[1].split()[0].split("|")
    return {"generic_plans": int(generic), "custom_plans": int(custom)}


# ---------------------------------------------------------------------------
# Facts
# ---------------------------------------------------------------------------


def node_name(node: dict) -> str:
    kind = node["Node Type"]
    if node.get("Index Name"):
        kind += f" using {node['Index Name']}"
    if node.get("Relation Name"):
        kind += f" on {node['Relation Name']}"
    if node.get("CTE Name"):
        kind += f" on {node['CTE Name']}"
    if node.get("Function Name"):
        kind += f" on {node['Function Name']}()"
    return kind


def children(node: dict):
    return node.get("Plans") or []


def leftmost_leaf(node: dict) -> dict:
    while True:
        main = [c for c in children(node)
                if c.get("Parent Relationship") not in ("InitPlan", "SubPlan")]
        if not main:
            return node
        node = main[0]


def rows_of(node: dict) -> float:
    return node.get("Actual Rows", 0) * node.get("Actual Loops", 1)


def blocking_kind(node: dict):
    """The node's name if it consumes its whole input before it returns a
    row, and how many rows that input is."""
    kind = node["Node Type"]
    strategy = node.get("Strategy")
    if kind == "Sort" or (kind == "Aggregate" and strategy in ("Hashed", "Mixed", "Plain")) \
            or (kind == "SetOp" and strategy == "Hashed"):
        return node_name(node) + (f" ({strategy})" if strategy else ""), \
            sum(rows_of(c) for c in children(node))
    if kind in ("Hash", "Materialize"):
        return node_name(node), rows_of(node)
    return None


def facts_of(plan: dict) -> dict:
    root = plan["Plan"]
    scans, ctes, blocking, heap = set(), set(), set(), set()
    ctes_by_name = {}

    def walk(node, under_limit):
        if node["Node Type"] == "Limit":
            under_limit = True
        name = node.get("Subplan Name") or ""
        if node.get("Parent Relationship") == "InitPlan" and name.startswith("CTE "):
            ctes.add(name[4:])
            ctes_by_name[name[4:]] = node
        if node.get("Relation Name") or node.get("Index Name"):
            scans.add(node_name(node))
        if under_limit:
            found = blocking_kind(node)
            if found and found[1] >= LARGE_ROWS:
                blocking.add(found[0])
        if node["Node Type"] == "Index Only Scan":
            fetches = node.get("Heap Fetches", 0)
            if fetches > max(HEAP_FETCH_FLOOR, HEAP_FETCH_SHARE * rows_of(node)):
                heap.add(node_name(node))
        for c in children(node):
            # An InitPlan or SubPlan is evaluated by itself, not streamed
            # into the Limit above it (the bounded `count(*)` of a probe is
            # one); its own Limits are checked inside it.
            separate = c.get("Parent Relationship") in ("InitPlan", "SubPlan")
            walk(c, False if separate else under_limit)

    walk(root, False)
    leaf = leftmost_leaf(root)
    driver = node_name(leaf)
    if leaf["Node Type"] == "CTE Scan" and leaf.get("CTE Name") in ctes_by_name:
        driver += " <- " + node_name(leftmost_leaf(ctes_by_name[leaf["CTE Name"]]))
    return {"driver": driver, "scans": sorted(scans), "ctes": sorted(ctes),
            "blocking": sorted(blocking), "heap": sorted(heap),
            "ms": plan.get("Execution Time", 0.0), "planning_ms": plan.get("Planning Time", 0.0)}


def shape_label(stmt: dict) -> str:
    """A reader's guess at what a shape is; only an aid, never compared."""
    sql, path = stmt["sql"], stmt["path"]
    if path == "fetch_more":
        return "fetch more"
    head = sql[:80]
    for prefix, label in (("WITH probe_role", "probe roles"), ("WITH probe_walk", "probe walk"),
                          ("WITH ask_", "which-relate ask"), ("WITH candidates", "candidates read"),
                          ("WITH referenced", "children read (referenced)")):
        if head.startswith(prefix):
            return label
    if '"parent_decls"' in sql:
        return "parents read"
    if '"container_instances"' in sql:
        return "containers read"
    if '"contained_instances"' in sql:
        return "contained read"
    if head.startswith('SELECT "index"."symbol_refs"'):
        return "children read (refs)"
    if head.startswith('SELECT "index"."symbols"'):
        return "own read"
    if head.startswith('SELECT "index"."symbol_instances"."id"'):
        return "instance ids"
    return "other: " + " ".join(sql.split()[:6])


# ---------------------------------------------------------------------------
# Collection
# ---------------------------------------------------------------------------


def chosen_statements(stmts: list):
    """(the statements to explain, the ones not explained and why): only
    gated reads, and at most PER_SHAPE distinct bind sets per shape, the
    first by their text (not by the order they were issued in, which can
    vary)."""
    skipped, chosen, per_shape, out = [], {}, {}, []
    for stmt in stmts:
        reason = refuse_reason(stmt)
        if reason:
            skipped.append({"seq": stmt["seq"], "path": stmt["path"], "reason": reason})
            continue
        chosen[(stmt["sql"], json.dumps(stmt["binds"]))] = stmt
    for key in sorted(chosen):
        n = per_shape.get(key[0], 0)
        per_shape[key[0]] = n + 1
        if n >= PER_SHAPE:
            skipped.append({"seq": chosen[key]["seq"], "shape": ap.sha16(key[0]),
                            "reason": f"more than {PER_SHAPE} bind sets of one shape"})
            continue
        out.append(chosen[key])
    return out, skipped


def collect(args, anchors: list, save_dir) -> dict:
    out = {}
    for anchor in anchors:
        started = time.monotonic()
        try:
            text, stmts, warm = traced_statements(args, anchor)
        except Exception as err:  # noqa: BLE001 - reported per anchor
            out[anchor["name"]] = {"error": str(err), "shapes": {}}
            print(f"! {anchor['name']}: {err}", flush=True)
            continue
        shapes = {}
        to_explain, skipped = chosen_statements(stmts)
        for stmt in to_explain:
            shape = ap.sha16(stmt["sql"])
            try:
                plan = explain_three_times(args.compose_dir, stmt)
            except Exception as err:  # noqa: BLE001
                skipped.append({"seq": stmt["seq"], "shape": shape, "reason": f"explain: {err}"[:300]})
                continue
            facts = facts_of(plan)
            if save_dir:
                (save_dir / f"{anchor['name']}.{stmt['seq']:03d}.{shape}.json").write_text(
                    json.dumps({"statement": stmt, "plan": plan}, indent=1))
            entry = shapes.setdefault(shape, {"label": shape_label(stmt), "occurrences": 0,
                                              "driver": set(), "scans": set(), "ctes": set(),
                                              "blocking": set(), "heap": set(), "ms": []})
            entry["occurrences"] += 1
            entry["driver"].add(facts["driver"])
            for f in ("scans", "ctes", "blocking", "heap"):
                entry[f].update(facts[f])
            entry["ms"].append(round(facts["ms"], 2))
        for entry in shapes.values():
            for f in ("driver", "scans", "ctes", "blocking", "heap"):
                entry[f] = sorted(entry[f])
        out[anchor["name"]] = {"request": text, "warm_s": round(warm, 3), "statements": len(stmts),
                               "skipped": skipped, "shapes": shapes}
        print(f"  {anchor['name']}: {len(stmts)} statements, {len(shapes)} read shapes explained, "
              f"{len(skipped)} not explained, warm {warm:.3f}s, "
              f"{time.monotonic() - started:.0f}s", flush=True)
    return out


STABLE = ("driver", "scans", "ctes", "blocking", "heap")


def violations(collected: dict) -> list:
    out = []
    for anchor, got in collected.items():
        for shape, e in got["shapes"].items():
            for node in e["blocking"]:
                out.append({"anchor": anchor, "shape": shape, "label": e["label"],
                            "fact": "blocking under a Limit", "node": node})
            for node in e["heap"]:
                out.append({"anchor": anchor, "shape": shape, "label": e["label"],
                            "fact": "heap fetches", "node": node})
    return out


def vkey(v: dict):
    return (v["anchor"], v["shape"], v["fact"], v["node"])


def print_times(collected: dict) -> None:
    for anchor, got in collected.items():
        for shape, e in sorted(got["shapes"].items()):
            slow = " SLOW" if max(e["ms"] or [0]) > SLOW_MS else ""
            print(f"  {anchor:28} {shape} {e['label']:28} x{e['occurrences']} "
                  f"warm ms {e['ms']}{slow}")


def not_explained(skipped: list) -> dict:
    """How many statements were not explained, by reason."""
    out = {}
    for s in skipped:
        out[s["reason"]] = out.get(s["reason"], 0) + 1
    return dict(sorted(out.items()))


def cmd_record(args, anchors, save_dir) -> int:
    collected = collect(args, anchors, save_dir)
    errors = {a: g["error"] for a, g in collected.items() if "error" in g}
    if errors:
        print(f"not recorded: {len(errors)} anchors failed: {errors}", file=sys.stderr)
        return 2
    known = sorted(violations(collected), key=vkey)
    doc = {
        "recorded": ap.utc_now(), "server": ap.server_identity(args),
        "index": ap.index_identity(args),
        "thresholds": {"large_rows": LARGE_ROWS, "heap_fetch_floor": HEAP_FETCH_FLOOR,
                       "heap_fetch_share": HEAP_FETCH_SHARE},
        "anchors": {a["name"]: {"kind": a["kind"], "query": a["query"], "covers": a["covers"],
                                "request": collected[a["name"]]["request"],
                                "not_explained": not_explained(collected[a["name"]]["skipped"]),
                                "shapes": {s: {f: e[f] for f in ("label",) + STABLE}
                                           for s, e in sorted(collected[a["name"]]["shapes"].items())}}
                    for a in anchors},
        "known_violations": known,
    }
    if args.anchors and EXPECTED.exists():
        # A partial record keeps the other anchors as they were.
        old = json.loads(EXPECTED.read_text())
        old["anchors"].update(doc["anchors"])
        names = set(doc["anchors"])
        doc["anchors"] = old["anchors"]
        doc["known_violations"] = sorted(
            [v for v in old["known_violations"] if v["anchor"] not in names] + known, key=vkey)
    EXPECTED.write_text(json.dumps(doc, indent=1, sort_keys=False) + "\n")
    print_times(collected)
    print(f"\nwrote {EXPECTED}: {sum(len(a['shapes']) for a in doc['anchors'].values())} "
          f"(anchor, shape) pairs, {len(doc['known_violations'])} known violations")
    for v in doc["known_violations"]:
        print(f"  KNOWN {v['fact']}: {v['anchor']} {v['shape']} ({v['label']}): {v['node']}")
    return 0


def cmd_check(args, anchors, save_dir) -> int:
    expected = json.loads(EXPECTED.read_text())
    collected = collect(args, anchors, save_dir)
    problems = 0
    for a in anchors:
        name, got = a["name"], collected[a["name"]]
        want = expected["anchors"].get(name)
        if want is None:
            print(f"NEW ANCHOR {name} (not in the expectations; run record)")
            problems += 1
            continue
        if "error" in got:
            print(f"ERROR {name}: {got['error']}")
            problems += 1
            continue
        for shape in sorted(set(want["shapes"]) | set(got["shapes"])):
            w, g = want["shapes"].get(shape), got["shapes"].get(shape)
            if w is None:
                print(f"NEW SHAPE {name} {shape} ({g['label']}): driver {g['driver']}")
                problems += 1
            elif g is None:
                print(f"SHAPE GONE {name} {shape} ({w['label']})")
                problems += 1
            else:
                for f in STABLE:
                    if w[f] != g[f]:
                        print(f"CHANGED {name} {shape} ({w['label']}) {f}: {w[f]} -> {g[f]}")
                        problems += 1
    known = {vkey(v) for v in expected["known_violations"]}
    names = {a["name"] for a in anchors}
    now = {vkey(v): v for v in violations(collected)}
    for k, v in sorted(now.items()):
        if k not in known:
            print(f"NEW VIOLATION {v['fact']}: {v['anchor']} {v['shape']} ({v['label']}): {v['node']}")
            problems += 1
    for k in sorted(known - set(now)):
        if k[0] in names:
            print(f"KNOWN VIOLATION GONE {k[2]}: {k[0]} {k[1]}: {k[3]} (update with record)")
    print_times(collected)
    print(f"\n{problems} differences from {EXPECTED.name}" if problems else
          f"\nidentical: every fact as in {EXPECTED.name} "
          f"({len(known)} known violations still present)")
    return 1 if problems else 0


# ---------------------------------------------------------------------------
# Generic plans (`generic-record`, `generic-check`)
# ---------------------------------------------------------------------------

GENERIC_EXPECTED = ap.HERE / "plans.generic.expected.json"
# Reported (never asserted) as materially slower: the generic plan's warm
# time above SLOWER_FACTOR times the custom plan's and SLOWER_MS more.
SLOWER_FACTOR = 1.5
SLOWER_MS = 5.0


def try_explain(compose_dir: str, stmt: dict, modes):
    """(plans, None) or (None, error): a generic plan may run into the
    statement timeout, which ends only its own session."""
    try:
        return explain_in_modes(compose_dir, stmt, modes), None
    except Exception as err:  # noqa: BLE001 - recorded per statement
        return None, str(err)[-300:]


def collect_generic(args, anchors: list, save_dir) -> dict:
    """Per (anchor, shape): the facts of the custom plan (`force_custom_plan`,
    the control) and of the generic plan (`force_generic_plan`) of the same
    statement with the same binds, which facts differ, the warm times and
    planning times of both, and what `auto` chose (`auto_choice`)."""
    out = {}
    for anchor in anchors:
        started = time.monotonic()
        try:
            text, stmts, warm = traced_statements(args, anchor)
        except Exception as err:  # noqa: BLE001 - reported per anchor
            out[anchor["name"]] = {"error": str(err), "shapes": {}}
            print(f"! {anchor['name']}: {err}", flush=True)
            continue
        shapes = {}
        to_explain, skipped = chosen_statements(stmts)
        for stmt in to_explain:
            shape = ap.sha16(stmt["sql"])
            # The server's default first (as `check` explains it), then the
            # forced custom plan: the control is that the two agree.
            plans, c_err = try_explain(args.compose_dir, stmt, (None, "force_custom_plan"))
            if plans is None:
                skipped.append({"seq": stmt["seq"], "shape": shape,
                                "reason": f"explain custom: {c_err}"})
                continue
            default, custom = plans
            generic, g_err = try_explain(args.compose_dir, stmt, ("force_generic_plan",))
            generic = generic[0] if generic else None
            try:
                auto = auto_choice(args.compose_dir, stmt)
            except Exception as err:  # noqa: BLE001
                auto = {"error": str(err)[-300:]}
            if save_dir:
                (save_dir / f"{anchor['name']}.{stmt['seq']:03d}.{shape}.json").write_text(
                    json.dumps({"statement": stmt, "default": default, "custom": custom,
                                "generic": generic,
                                "generic_error": g_err, "auto": auto}, indent=1))
            c = facts_of(custom)
            d = facts_of(default)
            g = facts_of(generic) if generic else None
            e = shapes.setdefault(shape, {
                "label": shape_label(stmt), "occurrences": 0,
                "custom": {f: set() for f in STABLE}, "generic": {f: set() for f in STABLE},
                "control": set(), "differs": set(), "generic_errors": 0, "auto_generic_plans": [],
                "custom_ms": [], "generic_ms": [], "custom_planning_ms": [],
                "generic_planning_ms": []})
            e["occurrences"] += 1
            e["custom"]["driver"].add(c["driver"])
            for f in STABLE[1:]:
                e["custom"][f].update(c[f])
            for f in STABLE:
                if d[f] != c[f]:
                    e["control"].add(f)
            e["custom_ms"].append(round(c["ms"], 2))
            e["custom_planning_ms"].append(round(c["planning_ms"], 2))
            if g is None:
                e["generic_errors"] += 1
                e["differs"].add("error")
            else:
                e["generic"]["driver"].add(g["driver"])
                for f in STABLE[1:]:
                    e["generic"][f].update(g[f])
                e["generic_ms"].append(round(g["ms"], 2))
                e["generic_planning_ms"].append(round(g["planning_ms"], 2))
                for f in STABLE:
                    want = c[f] if f != "driver" else [c[f]]
                    got = g[f] if f != "driver" else [g[f]]
                    if sorted(want) != sorted(got):
                        e["differs"].add(f)
            e["auto_generic_plans"].append(auto.get("generic_plans", -1))
        for e in shapes.values():
            for side in ("custom", "generic"):
                e[side] = {f: sorted(v) for f, v in e[side].items()}
            e["differs"] = sorted(e["differs"])
            e["control"] = sorted(e["control"])
            e["auto_switches"] = any(n > 0 for n in e["auto_generic_plans"])
        out[anchor["name"]] = {"request": text, "statements": len(stmts), "skipped": skipped,
                               "shapes": shapes}
        print(f"  {anchor['name']}: {len(stmts)} statements, {len(shapes)} read shapes, "
              f"{sum(1 for e in shapes.values() if e['differs'])} with a different generic "
              f"plan, {time.monotonic() - started:.0f}s", flush=True)
    return out


GENERIC_STABLE = ("generic", "differs", "auto_switches")


def control_mismatches(collected: dict) -> list:
    """Where the forced custom plan's facts are not those of the plan the
    same session got under the server's default (`auto`, first three
    executions, as `check` explains it): the control, which must agree."""
    return [f"{anchor} {shape} ({e['label']}) {f}: default and force_custom_plan differ"
            for anchor, got in collected.items() for shape, e in got["shapes"].items()
            for f in e["control"]]


def drift(collected: dict) -> list:
    """Where the custom plan is not what `plans.expected.json` holds: plans
    moved since `record` (statistics, an upload).  Printed, not failed on:
    `check` is the check of that."""
    if not EXPECTED.exists():
        return []
    want = json.loads(EXPECTED.read_text())["anchors"]
    out = []
    for anchor, got in collected.items():
        for shape, e in got["shapes"].items():
            w = want.get(anchor, {}).get("shapes", {}).get(shape)
            if w is None:
                out.append(f"{anchor} {shape} ({e['label']}): not in {EXPECTED.name}")
                continue
            out.extend(f"{anchor} {shape} ({e['label']}) {f}: {EXPECTED.name} {w[f]}, "
                       f"now {e['custom'][f]}" for f in STABLE if w[f] != e["custom"][f])
    return out


def slower(e: dict) -> bool:
    if not e["generic_ms"] or not e["custom_ms"]:
        return False
    c, g = max(e["custom_ms"]), max(e["generic_ms"])
    return g > SLOWER_FACTOR * c and g > c + SLOWER_MS


def print_generic(collected: dict) -> None:
    rows = [(a, s, e) for a, got in collected.items() for s, e in sorted(got["shapes"].items())]
    differ = [r for r in rows if r[2]["differs"] or slower(r[2])]
    print(f"\n{len(rows)} (anchor, shape) pairs; generic plan differs or is slower on "
          f"{len(differ)}; shapes: {len({r[1] for r in rows})} seen, "
          f"{len({r[1] for r in differ})} differ")
    for a, s, e in differ:
        print(f"  {a:28} {s} {e['label']:28} differs {e['differs'] or '-'}"
              f"{' SLOWER' if slower(e) else ''} auto generic plans {e['auto_generic_plans']}\n"
              f"      custom  ms {e['custom_ms']} driver {e['custom']['driver']}\n"
              f"      generic ms {e['generic_ms']} driver {e['generic']['driver']}"
              f" blocking {e['generic']['blocking']}")
    plan_ms = [m for _, _, e in rows for m in e["custom_planning_ms"]]
    if plan_ms:
        plan_ms.sort()
        print(f"custom planning ms over {len(plan_ms)} statements: median "
              f"{plan_ms[len(plan_ms) // 2]}, max {plan_ms[-1]}, sum {round(sum(plan_ms), 1)}")


def generic_doc(args, anchors, collected) -> dict:
    return {
        "recorded": ap.utc_now(), "server": ap.server_identity(args),
        "index": ap.index_identity(args),
        "anchors": {a["name"]: {"request": collected[a["name"]]["request"],
                                "shapes": {s: {"label": e["label"],
                                               **{f: e[f] for f in GENERIC_STABLE}}
                                           for s, e in sorted(collected[a["name"]]["shapes"].items())}}
                    for a in anchors},
    }


def cmd_generic_record(args, anchors, save_dir) -> int:
    collected = collect_generic(args, anchors, save_dir)
    errors = {a: g["error"] for a, g in collected.items() if "error" in g}
    if errors:
        print(f"not recorded: {len(errors)} anchors failed: {errors}", file=sys.stderr)
        return 2
    doc = generic_doc(args, anchors, collected)
    if args.anchors and GENERIC_EXPECTED.exists():
        old = json.loads(GENERIC_EXPECTED.read_text())
        old["anchors"].update(doc["anchors"])
        doc["anchors"] = old["anchors"]
    GENERIC_EXPECTED.write_text(json.dumps(doc, indent=1) + "\n")
    print_generic(collected)
    mismatches = control_mismatches(collected)
    for m in mismatches:
        print(f"  CONTROL {m}")
    moved = drift(collected)
    for m in moved:
        print(f"  DRIFT {m}")
    print(f"\nwrote {GENERIC_EXPECTED}; {len(mismatches)} control mismatches; "
          f"{len(moved)} facts moved from {EXPECTED.name} (run `check`)")
    return 0


def cmd_generic_check(args, anchors, save_dir) -> int:
    expected = json.loads(GENERIC_EXPECTED.read_text())
    collected = collect_generic(args, anchors, save_dir)
    problems = 0
    for a in anchors:
        name, got = a["name"], collected[a["name"]]
        want = expected["anchors"].get(name)
        if want is None or "error" in got:
            print(f"ERROR {name}: {got.get('error', 'not in the expectations; run generic-record')}")
            problems += 1
            continue
        for shape in sorted(set(want["shapes"]) | set(got["shapes"])):
            w, g = want["shapes"].get(shape), got["shapes"].get(shape)
            if w is None:
                print(f"NEW SHAPE {name} {shape} ({g['label']}): generic differs {g['differs']}, "
                      f"auto switches {g['auto_switches']}")
                problems += 1
            elif g is None:
                print(f"SHAPE GONE {name} {shape} ({w['label']})")
                problems += 1
            else:
                for f in GENERIC_STABLE:
                    if w[f] != g[f]:
                        print(f"CHANGED {name} {shape} ({w['label']}) {f}: {w[f]} -> {g[f]}")
                        problems += 1
    mismatches = control_mismatches(collected)
    for m in mismatches:
        print(f"CONTROL {m}")
    problems += len(mismatches)
    moved = drift(collected)
    for m in moved:
        print(f"DRIFT {m}")
    print_generic(collected)
    print(f"\n{problems} differences from {GENERIC_EXPECTED.name} or the control"
          if problems else f"\nidentical: every generic fact as in {GENERIC_EXPECTED.name}, "
          f"every custom plan as under the default"
          + (f" ({len(moved)} facts moved from {EXPECTED.name}: run `check`)" if moved else ""))
    return 1 if problems else 0


COMMANDS = {"record": cmd_record, "check": cmd_check,
            "generic-record": cmd_generic_record, "generic-check": cmd_generic_check}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_common_args(parser)
    parser.add_argument("cmd", choices=tuple(COMMANDS))
    parser.add_argument("--anchors", default="", help="comma-separated anchor names (default all)")
    parser.add_argument("--save", default="",
                        help=f"keep every statement and its warm plan(s) under {DEFAULT_SAVE_ROOT}/<LABEL>/plans/ "
                             "(generic-*: <LABEL>/generic/)")
    args = parser.parse_args()
    anchors = read_anchors()
    if args.anchors:
        wanted = set(args.anchors.split(","))
        unknown = wanted - {a["name"] for a in anchors}
        if unknown:
            print(f"unknown anchors: {sorted(unknown)}", file=sys.stderr)
            return 2
        anchors = [a for a in anchors if a["name"] in wanted]
    save_dir = None
    if args.save:
        save_dir = Path(DEFAULT_SAVE_ROOT) / args.save / (
            "generic" if args.cmd.startswith("generic") else "plans")
        save_dir.mkdir(parents=True, exist_ok=True)
    return COMMANDS[args.cmd](args, anchors, save_dir)


if __name__ == "__main__":
    sys.exit(main())
