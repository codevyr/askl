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
  gather    a parallel Gather (not Gather Merge) under a Limit: the Limit
            keeps whichever rows the workers deliver first, so a cut read
            planned this way returns a different subset from run to run

`record` writes them to `plans.expected.json`; a violation of the last
three seen at record time is written down as a KNOWN violation.  `check`
reports every fact that changed, every shape that appeared or disappeared,
every violation that is new and every known one that went away.  The third
run's execution time is printed and never compared.

Plans follow the planner's statistics, and the server re-analyses at every
start (`ASKL_BOOT_ANALYZE=force`, the default).  So `record` also writes the
statistics of the tables the reads touch (`pg_class.reltuples`/`relpages`,
`pg_stat_user_tables.last_analyze`/`last_autoanalyze`, and a digest of their
`pg_stats` rows), and `check` tells the two kinds of difference apart: a fact
that changed on a plan whose tables kept their statistics (exit 1, a
regression to look at) and one whose tables were re-analysed since (exit 3,
drift: the statistics changed since the expectations were recorded).

    plans.py replay LABEL                re-explain a saved run's statements now
    plans.py check --baseline LABEL      compare with the baseline replayed now

`replay` explains the statements a `--save LABEL` run kept, with their binds,
under today's statistics and compares their facts with those the run saw: the
same statements, two sets of statistics, so every difference is drift.
`check --baseline LABEL` compares today's statements with LABEL's statements
replayed today: a baseline and a candidate under the same statistics.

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

Safety, enforced here (`refuse_reason`): only statements whose trace path is
a read (`cached_read`, `direct_load`, `fetch_more`) and whose text is a
single SELECT / WITH ... SELECT are explained; outside quoted literals and
names the text may hold no backslash, comment, dollar quote, semicolon,
prefixed literal (`E''`, `U&''`), psql variable, writing keyword, function
with side effects or row lock; every bind value must be exactly one literal
of its type's grammar.  Every psql session is `BEGIN READ ONLY` ...
`ROLLBACK` with `statement_timeout` 30 s and ON_ERROR_STOP, as `--db-user`
(see README, "Safety", for the read-only role to use).  The PREPARE / SET
LOCAL / EXECUTE wrapper is made by the tool, never taken from the log.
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
# The schema whose tables' statistics the expectations record.
STATS_SCHEMA = "index"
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
    if kind == "has-more":
        # The containment listing (`kind=has`) of the lowest container the
        # answer shows holding something.
        parents = sorted({h["parent"] for h in answer.get("has_edges") or []}, key=int)
        return f"/v1/symbol/{parents[0]}/references?kind=has&limit=50" if parents else None
    if kind == "instances-under-more":
        # The instances of one symbol under one containing symbol (`parent=`,
        # what a client pages for a node split by containment context): the
        # lowest (child, parent) pair of the answer's containment.
        pairs = sorted({(h["child"], h["parent"]) for h in answer.get("has_edges") or []},
                       key=lambda p: (int(p[0]), int(p[1])))
        return (f"/v1/symbol/{pairs[0][0]}/instances?parent={pairs[0][1]}&limit=50"
                if pairs else None)
    raise ValueError(f"unknown anchor kind {kind!r}")


ENDPOINT_OF = {
    "refs-more": "/v1/symbol/{symbol_id}/references",
    "instances-more": "/v1/symbol/{symbol_id}/instances",
    "occurrences-more": "/v1/edge/{from_symbol}/{to_symbol}/occurrences",
    "has-more": "/v1/symbol/{symbol_id}/references",
    "instances-under-more": "/v1/symbol/{symbol_id}/instances",
}


def log_since() -> str:
    # One second of slack against the log's clock resolution.
    t = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(seconds=1)
    return t.strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def traced_statements(args, anchor: dict):
    """(request text, statements of its third run, warm seconds)."""
    text, block, secs = traced_block(args, anchor)
    return text, (block or {}).get("statements", []), secs


def traced_block(args, anchor: dict):
    """(request text, the trace block of its third run, warm seconds); the
    block is None for a fetch-more anchor whose answer offers no more."""
    text = ap.full_query(args.project, anchor["query"])
    endpoint = "/query"
    for run in (1, 2, 3):
        if run == 3 and anchor["kind"] == "query":
            since = log_since()
        status, body, secs, headers = ap.http_headers(args.server, "POST", "/query",
                                                      text.encode())
        if status != 200:
            raise RuntimeError(f"HTTP {status}: {body[:200]!r}")
    if anchor["kind"] != "query":
        path = fetch_more_path(anchor["kind"], json.loads(body))
        if path is None:
            return None, None, 0.0
        endpoint, text = ENDPOINT_OF[anchor["kind"]], path
        for run in (1, 2, 3):
            if run == 3:
                since = log_since()
            status, body, secs, headers = ap.http_headers(args.server, "GET", path)
            if status != 200:
                raise RuntimeError(f"GET {path}: HTTP {status}: {body[:200]!r}")
    # The third run's own block, by the number the server sent back with
    # it (a server from before the header: the last block, refused when
    # the log shows a loss).
    block = ap.traced_request(args.compose_dir, since, endpoint, text,
                              request=ap.trace_number(headers))
    return text, block, secs


# ---------------------------------------------------------------------------
# The read-only gate
# ---------------------------------------------------------------------------


# Functions a SELECT can call that act outside the statement (end or signal
# backends, reload the configuration, touch files or large objects, reach
# other servers, change settings or sequences, take locks, sleep, run a query
# given as text), by name or by the prefix of their family.  The read-only
# transaction and a read-only role (README, "Safety") stop the writes among
# them; this refuses them all before psql sees them.
SIDE_EFFECT_FUNCTIONS = {
    "pg_terminate_backend", "pg_cancel_backend", "pg_reload_conf", "pg_rotate_logfile",
    "pg_promote", "pg_switch_wal", "pg_create_restore_point", "pg_backup_start",
    "pg_backup_stop", "pg_log_backend_memory_contexts", "pg_notify", "set_config",
    "nextval", "setval", "pg_sleep", "pg_sleep_for", "pg_sleep_until", "pg_ls_dir",
    "pg_file_write", "pg_file_rename", "pg_file_unlink", "loread", "lowrite", "copy",
    "ts_stat", "ts_rewrite", "txid_current", "pg_current_xact_id",
    "pg_import_system_collations",
}
SIDE_EFFECT_PREFIXES = ("lo_", "dblink", "pg_advisory", "pg_try_advisory", "pg_read_",
                        "pg_ls_", "pg_stat_reset", "pg_replication_", "pg_drop_replication",
                        "pg_create_logical", "pg_create_physical", "pg_logical_",
                        "pg_file_", "query_to_xml", "cursor_to_xml", "table_to_xml",
                        "schema_to_xml", "database_to_xml")
# `FOR UPDATE`, `FOR NO KEY UPDATE`, `FOR SHARE`, `FOR KEY SHARE`: row locks.
LOCKING_AFTER_FOR = {"UPDATE", "SHARE", "NO", "KEY"}


def is_word_char(ch: str) -> bool:
    return ch.isalnum() or ch == "_"


def quoted_end(sql: str, start: int, quote: str):
    """The index after the quoted run opened at `start` ('...' literal or
    "..." name, a doubled quote inside being one quote character), or None
    when it is not closed."""
    at = start + 1
    while True:
        at = sql.find(quote, at)
        if at < 0:
            return None
        if sql.startswith(quote, at + 1):
            at += 2
            continue
        return at + 1


def sql_tokens(sql: str):
    """(tokens, refusal) of one statement's text: tokens are ("word", text)
    for a bare word, ("name", text) for a quoted name, ("literal", text),
    ("param", "$n") and ("char", c) for anything else; refusal says why the
    text is not let through (then tokens are those before it).

    Outside quotes, refused: a backslash (a psql meta-command), a comment
    (`--`, `/*`, which can hide a quote from a scanner), a dollar quote (a
    literal this scanner does not delimit), a semicolon (a second
    statement), a colon not part of `::` (a psql variable), and a quote
    straight after a word or `&` (`E'...'` escapes, `U&'...'` / `U&"..."`
    unicode escapes and every other prefixed literal)."""
    tokens, at, n = [], 0, len(sql)
    while at < n:
        ch = sql[at]
        if ch in ("'", '"'):
            if at > 0 and (is_word_char(sql[at - 1]) or sql[at - 1] == "&"):
                return tokens, "a prefixed string literal (E'', U&'' ...)"
            end = quoted_end(sql, at, ch)
            if end is None:
                return tokens, "an unterminated quoted literal or name"
            body = sql[at + 1:end - 1].replace(ch + ch, ch)
            tokens.append(("literal" if ch == "'" else "name", body))
            at = end
        elif ch == "\\":
            return tokens, "a backslash outside quotes"
        elif sql.startswith("--", at) or sql.startswith("/*", at):
            return tokens, "a comment"
        elif ch == "$":
            end = at + 1
            while end < n and sql[end] in "0123456789":
                end += 1
            if end == at + 1:
                return tokens, "a dollar quote"
            tokens.append(("param", sql[at:end]))
            at = end
        elif ch == ";":
            return tokens, "more than one statement"
        elif ch == ":":
            if not sql.startswith("::", at):
                return tokens, "a colon outside quotes (a psql variable)"
            tokens.append(("char", "::"))
            at += 2
        elif is_word_char(ch):
            end = at + 1
            # `$` continues an identifier (Postgres), it does not start one.
            while end < n and (is_word_char(sql[end]) or sql[end] == "$"):
                end += 1
            tokens.append(("word", sql[at:end]))
            at = end
        else:
            if not ch.isspace():
                tokens.append(("char", ch))
            at += 1
    return tokens, None


def sql_refusal(sql: str):
    """Why this statement text must not reach psql, or None: it must be one
    `SELECT` / `WITH ... SELECT` (`sql_tokens`) with no writing keyword, no
    function with side effects, and no row lock."""
    if not isinstance(sql, str):
        return "the text is not a string"
    tokens, refusal = sql_tokens(sql)
    if refusal:
        return refusal
    words = [t.upper() for kind, t in tokens if kind == "word"]
    if not words or words[0] not in ("SELECT", "WITH"):
        return "not a SELECT"
    writing = sorted(set(words) & WRITING_WORDS)
    if writing:
        return f"writing keyword {writing[0]}"
    for kind, text in tokens:
        if kind in ("word", "name"):
            name = text.lower()
            if name in SIDE_EFFECT_FUNCTIONS or name.startswith(SIDE_EFFECT_PREFIXES):
                return f"a function with side effects: {text}"
    for first, second in zip(words, words[1:]):
        if first == "FOR" and second in LOCKING_AFTER_FOR:
            return f"a row lock: FOR {second}"
    return None


# What `sql_trace.rs` (`literal`) renders a bind of each type as, by the
# grammar of its value.  Any other type is refused.
INTEGER_TYPES = {"int2", "int4", "int8"}
FLOAT_TYPES = {"float4", "float8"}
TEXT_TYPES = {"text", "varchar"}
SCALAR_TYPES = INTEGER_TYPES | FLOAT_TYPES | TEXT_TYPES | {"bool", "bytea"}
DIGITS = "0123456789"
HEX_DIGITS = "0123456789abcdef"


def scalar_end(sql_type: str, value: str, at: int):
    """The index after one literal of `sql_type` starting at `at` in
    `value`, or None when there is none: `NULL`; an integer (an optional
    minus, then ASCII digits); a float (the same, then optionally a point and
    digits: Rust's `Display`, which never writes an exponent; NaN and inf are
    not SQL literals); `true` / `false`; a text literal ('...', a quote inside
    doubled, no NUL); a bytea literal ('\\x' then hex digits)."""
    if value.startswith("NULL", at):
        return at + 4
    if sql_type in INTEGER_TYPES or sql_type in FLOAT_TYPES:
        end = at + 1 if value.startswith("-", at) else at
        digits = end
        while end < len(value) and value[end] in DIGITS:
            end += 1
        if end == digits:
            return None
        if sql_type in FLOAT_TYPES and value.startswith(".", end):
            fraction = end + 1
            end = fraction
            while end < len(value) and value[end] in DIGITS:
                end += 1
            if end == fraction:
                return None
        return end
    if sql_type == "bool":
        for word in ("true", "false"):
            if value.startswith(word, at):
                return at + len(word)
        return None
    if sql_type in TEXT_TYPES:
        if not value.startswith("'", at):
            return None
        end = quoted_end(value, at, "'")
        if end is None or "\x00" in value[at:end]:
            return None
        return end
    if sql_type == "bytea":
        if not value.startswith("'\\x", at):
            return None
        end = at + 3
        while end < len(value) and value[end] in HEX_DIGITS:
            end += 1
        if not value.startswith("'", end) or (end - at - 3) % 2:
            return None
        return end + 1
    return None


def bind_refusal(bind) -> str:
    """Why this bind cannot be pasted into `CAST(<value> AS <type>)`, or
    None: its type must be one the engine binds and the trace renders, and
    its value exactly one literal of that type's grammar (`scalar_end`; an
    array `ARRAY[e,...]` of such literals), nothing before or after it.  A
    value of the grammar is one token (or one bracketed list of them) that
    cannot end the CAST, so nothing in it can reach SQL or psql as code."""
    if not (isinstance(bind, dict) and set(bind) == {"type", "value"}
            and isinstance(bind["type"], str) and isinstance(bind["value"], str)):
        return "a bind that is not {type, value} strings"
    sql_type, value = bind["type"], bind["value"]
    element = sql_type[:-2] if sql_type.endswith("[]") else None
    if (element or sql_type) not in SCALAR_TYPES:
        return f"a bind of type {sql_type!r} cannot be written as a literal"
    if element is None or value == "NULL":
        end = scalar_end(sql_type if element is None else "int8", value, 0)
    elif value.startswith("ARRAY["):
        end = len("ARRAY[")
        if not value.startswith("]", end):
            while True:
                end = scalar_end(element, value, end)
                if end is None or not value.startswith(",", end):
                    break
                end += 1
        end = end + 1 if end is not None and value.startswith("]", end) else None
    else:
        end = None
    if end != len(value):
        return f"a {sql_type} bind whose value is not one {sql_type} literal: {value[:80]!r}"
    return None


def refuse_reason(stmt: dict):
    """Why this statement must not be run by EXPLAIN ANALYZE, or None."""
    if stmt.get("path") not in READ_PATHS:
        return f"path {stmt.get('path')} is not a read"
    refusal = sql_refusal(stmt.get("sql"))
    if refusal:
        return refusal
    binds = stmt.get("binds")
    if not isinstance(binds, list):
        return "binds that are not a list"
    for b in binds:
        refusal = bind_refusal(b)
        if refusal:
            return refusal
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
    scans, ctes, blocking, heap, gather, relations = set(), set(), set(), set(), set(), set()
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
        if node.get("Relation Name"):
            relations.add(node["Relation Name"])
        if under_limit and node["Node Type"] == "Gather":
            # `Gather Merge` keeps its workers' order; a plain `Gather`
            # interleaves their rows as they come.
            gather.add("Gather <- " + node_name(leftmost_leaf(node)))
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
            "blocking": sorted(blocking), "heap": sorted(heap), "gather": sorted(gather),
            "relations": sorted(relations),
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
# Statistics
# ---------------------------------------------------------------------------

STAT_FIELDS = ("reltuples", "relpages", "last_analyze", "last_autoanalyze", "pg_stats_md5")
# What the planner estimates from.  A table analysed again whose sample gave
# the same statistics has a new `last_analyze` and plans as before.
PLANNER_FIELDS = ("reltuples", "relpages", "pg_stats_md5")


def statistics(compose_dir: str, tables) -> dict:
    """The planner's statistics of `tables` (of schema STATS_SCHEMA), read
    only: per table its `pg_class.reltuples` and `relpages`, the times
    `pg_stat_user_tables` says it was last analysed by hand (the server's
    start-up pass counts as by hand) and by autovacuum, and the MD5 of its
    `pg_stats` rows (null fraction, distinct count, most common values and
    their frequencies, histogram, correlation of every column): what the
    planner estimates from.  The `pg_stat_*` times live in shared memory and
    are lost in crash recovery; `pg_class` and `pg_stats` are catalog data."""
    names = sorted(set(tables))
    if not names:
        return {}
    for name in names:
        if not all(c.isalnum() or c == "_" for c in name):
            raise ValueError(f"odd table name {name!r}")
    listed = ", ".join(f"'{n}'" for n in names)
    rows = ap.psql_rows(compose_dir, f"""
        SELECT c.relname, c.reltuples::bigint, c.relpages,
               coalesce(s.last_analyze::text, ''), coalesce(s.last_autoanalyze::text, ''),
               md5(coalesce((SELECT string_agg(concat_ws(',', st.attname, st.null_frac,
                                                         st.n_distinct, st.most_common_vals::text,
                                                         st.most_common_freqs::text,
                                                         st.histogram_bounds::text, st.correlation),
                                               ';' ORDER BY st.attname)
                             FROM pg_stats st
                             WHERE st.schemaname = '{STATS_SCHEMA}' AND st.tablename = c.relname),
                            ''))
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        LEFT JOIN pg_stat_user_tables s ON s.relid = c.oid
        WHERE n.nspname = '{STATS_SCHEMA}' AND c.relname IN ({listed})
        ORDER BY c.relname""")
    return {r[0]: {"reltuples": int(r[1]), "relpages": int(r[2]), "last_analyze": r[3] or None,
                   "last_autoanalyze": r[4] or None, "pg_stats_md5": r[5]} for r in rows}


def touched_tables(*collections) -> set:
    """Every table some explained plan reads."""
    return {t for collected in collections for got in collected.values()
            for e in got["shapes"].values() for t in e.get("relations", [])}


def statistics_changes(then: dict, now: dict) -> dict:
    """Per table whose statistics are not what they were: the fields that
    moved, as (then, now)."""
    out = {}
    for table in sorted(set(then) | set(now)):
        a, b = then.get(table, {}), now.get(table, {})
        moved = {f: (a.get(f), b.get(f)) for f in STAT_FIELDS if a.get(f) != b.get(f)}
        if moved:
            out[table] = moved
    return out


def planner_changed(changes: dict) -> set:
    """The tables whose planner statistics moved (not only their times)."""
    return {t for t, moved in changes.items() if set(moved) & set(PLANNER_FIELDS)}


def print_statistics_changes(changes: dict, then_label: str) -> None:
    if not changes:
        print(f"statistics: unchanged since {then_label} (every table the reads touch)")
        return
    print(f"STATISTICS CHANGED since {then_label}: {len(changes)} tables analysed again, "
          f"{len(planner_changed(changes))} of them with other planner statistics")
    for table, moved in changes.items():
        said = ", ".join(f"{f} {a} -> {b}" for f, (a, b) in moved.items() if f != "pg_stats_md5")
        if "pg_stats_md5" in moved:
            said += (", " if said else "") + "pg_stats rows differ"
        print(f"  {table}: {said}")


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


def add_facts(shapes: dict, stmt: dict, facts: dict) -> None:
    """Fold one statement's plan facts into its shape's entry."""
    shape = ap.sha16(stmt["sql"])
    entry = shapes.setdefault(shape, {"label": shape_label(stmt), "occurrences": 0,
                                      **{f: set() for f in STABLE + ("relations",)}, "ms": []})
    entry["occurrences"] += 1
    entry["driver"].add(facts["driver"])
    for f in STABLE[1:] + ("relations",):
        entry[f].update(facts[f])
    entry["ms"].append(round(facts["ms"], 2))


def finish_shapes(shapes: dict) -> None:
    for entry in shapes.values():
        for f in STABLE + ("relations",):
            entry[f] = sorted(entry[f])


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
            if save_dir:
                (save_dir / f"{anchor['name']}.{stmt['seq']:03d}.{shape}.json").write_text(
                    json.dumps({"statement": stmt, "plan": plan}, indent=1))
            add_facts(shapes, stmt, facts_of(plan))
        finish_shapes(shapes)
        out[anchor["name"]] = {"request": text, "warm_s": round(warm, 3), "statements": len(stmts),
                               "skipped": skipped, "shapes": shapes}
        print(f"  {anchor['name']}: {len(stmts)} statements, {len(shapes)} read shapes explained, "
              f"{len(skipped)} not explained, warm {warm:.3f}s, "
              f"{time.monotonic() - started:.0f}s", flush=True)
    return out


STABLE = ("driver", "scans", "ctes", "blocking", "heap", "gather")
# The facts that are violations unless known, and what a violation is called.
VIOLATION_FACTS = (("blocking", "blocking under a Limit"), ("heap", "heap fetches"),
                   ("gather", "Gather under a Limit"))


def violations(collected: dict) -> list:
    out = []
    for anchor, got in collected.items():
        for shape, e in got["shapes"].items():
            for fact, name in VIOLATION_FACTS:
                for node in e.get(fact, []):
                    out.append({"anchor": anchor, "shape": shape, "label": e["label"],
                                "fact": name, "node": node})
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
        # What the plans were taken under; `check` compares it before it
        # judges a changed fact.
        "statistics": statistics(args.compose_dir, touched_tables(collected)),
        "anchors": {a["name"]: {"kind": a["kind"], "query": a["query"], "covers": a["covers"],
                                "request": collected[a["name"]]["request"],
                                "not_explained": not_explained(collected[a["name"]]["skipped"]),
                                "shapes": {s: {f: e[f] for f in ("label",) + STABLE + ("relations",)}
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
        # `doc` holds the statistics of the tables these anchors touch only;
        # the file holds those of every table some anchor touches.  Compare
        # the tables both name: one whose statistics moved means the kept
        # anchors were taken under other statistics, and the file can only
        # name one set.  The other tables keep their stored statistics, which
        # the kept anchors were taken under.
        stored = old.get("statistics") or {}
        moved = sorted(t for t, now in doc["statistics"].items()
                       if t in stored and stored[t] != now)
        if moved:
            print(f"statistics of {', '.join(moved)} changed since the kept anchors were "
                  "recorded: a partial record cannot hold both; record all anchors",
                  file=sys.stderr)
            return 2
        doc["statistics"] = dict(sorted({**stored, **doc["statistics"]}.items()))
    EXPECTED.write_text(json.dumps(doc, indent=1, sort_keys=False) + "\n")
    print_times(collected)
    print(f"\nwrote {EXPECTED}: {sum(len(a['shapes']) for a in doc['anchors'].values())} "
          f"(anchor, shape) pairs, {len(doc['known_violations'])} known violations")
    for v in doc["known_violations"]:
        print(f"  KNOWN {v['fact']}: {v['anchor']} {v['shape']} ({v['label']}): {v['node']}")
    return 0


def compare(want_doc: dict, collected: dict, anchors: list, then_label: str,
            changed_tables: set) -> tuple:
    """Print every difference between the facts of `want_doc` (an
    expectations document) and `collected`; return (regressions, drift).

    A difference on a shape whose plans read a table in `changed_tables`
    (statistics moved since `want_doc` was taken) is drift; any other is a
    regression.  A new or gone shape is a regression whatever the
    statistics: the shapes are the engine's SQL texts."""
    regressions, drift = 0, 0

    def report(kind_tables, line):
        nonlocal regressions, drift
        if kind_tables & changed_tables:
            drift += 1
            print(f"DRIFT {line} [statistics of {', '.join(sorted(kind_tables & changed_tables))} "
                  f"changed]")
        else:
            regressions += 1
            print(f"CHANGED {line} [same statistics]")

    shape_tables = {}
    for a in anchors:
        name, got = a["name"], collected[a["name"]]
        want = want_doc["anchors"].get(name)
        if want is None:
            print(f"NEW ANCHOR {name} (not in {then_label}; run record)")
            regressions += 1
            continue
        if "error" in got:
            print(f"ERROR {name}: {got['error']}")
            regressions += 1
            continue
        for shape in sorted(set(want["shapes"]) | set(got["shapes"])):
            w, g = want["shapes"].get(shape), got["shapes"].get(shape)
            if w is None:
                print(f"NEW SHAPE {name} {shape} ({g['label']}): driver {g['driver']}")
                regressions += 1
                continue
            if g is None:
                print(f"SHAPE GONE {name} {shape} ({w['label']})")
                regressions += 1
                continue
            tables = set(w.get("relations", [])) | set(g.get("relations", []))
            shape_tables[(name, shape)] = tables
            for f in STABLE:
                if f not in w:
                    # An expectations file older than the fact: nothing to
                    # compare with (record again).
                    print(f"NOT RECORDED {name} {shape} ({w['label']}) {f}: now {g[f]}")
                elif w[f] != g[f]:
                    report(tables, f"{name} {shape} ({w['label']}) {f}: {w[f]} -> {g[f]}")
    known = {vkey(v) for v in want_doc["known_violations"]}
    names = {a["name"] for a in anchors}
    now = {vkey(v): v for v in violations(collected)}
    for k, v in sorted(now.items()):
        if k not in known:
            report(shape_tables.get((k[0], k[1]), set()) or set(collected[k[0]]["shapes"]
                                                                  [k[1]].get("relations", [])),
                   f"NEW VIOLATION {v['fact']}: {v['anchor']} {v['shape']} ({v['label']}): "
                   f"{v['node']}")
    for k in sorted(known - set(now)):
        if k[0] in names:
            print(f"KNOWN VIOLATION GONE {k[2]}: {k[0]} {k[1]}: {k[3]} (update with record)")
    return regressions, drift


def verdict(regressions: int, drift: int, against: str) -> int:
    """Exit 1 on a regression, 3 when every difference is drift, 0 when
    there is none."""
    if regressions:
        print(f"\n{regressions} differences from {against} under the same statistics"
              + (f", and {drift} where the statistics changed" if drift else ""))
        return 1
    if drift:
        print(f"\nno difference under the same statistics; {drift} facts drifted where the "
              f"statistics changed since {against} (not a regression; see README)")
        return 3
    print(f"\nidentical: every fact as in {against}")
    return 0


def note_settings(compose_dir: str, expected: dict, path: Path) -> None:
    """Print how the server's settings differ from those `path` was recorded
    under.  A note, not a refusal: the facts are the plans psql gives for
    the logged statements, which the result cache and the timeout do not
    change; a cap that changes the statements shows as new and gone shapes."""
    now = {"settings": ap.server_settings(compose_dir)}
    for line in ap.settings_differences(expected.get("server", {}), now, path.name,
                                        "this server"):
        print(f"NOTE settings: {line}")


def cmd_check(args, anchors, save_dir) -> int:
    if args.baseline:
        return check_against_baseline(args, anchors, save_dir)
    expected = json.loads(EXPECTED.read_text())
    note_settings(args.compose_dir, expected, EXPECTED)
    collected = collect(args, anchors, save_dir)
    then = expected.get("statistics")
    if then is None:
        print(f"{EXPECTED.name} records no statistics: every changed fact is counted as a "
              f"regression, though it may be drift")
        changed = set()
    else:
        now = statistics(args.compose_dir, set(then) | touched_tables(collected))
        changes = statistics_changes(then, now)
        print_statistics_changes(changes, f"{EXPECTED.name} was recorded ({expected['recorded']})")
        changed = planner_changed(changes)
    regressions, drift = compare(expected, collected, anchors, EXPECTED.name, changed)
    print_times(collected)
    known = len(expected["known_violations"])
    print(f"({known} known violations in {EXPECTED.name})")
    return verdict(regressions, drift, EXPECTED.name)


# ---------------------------------------------------------------------------
# Replay: a saved run's statements under today's statistics
# ---------------------------------------------------------------------------


def saved_run(label: str) -> dict:
    """{anchor: [(statement, plan), ...]} of a `--save LABEL` run of record
    or check, in the order they were saved."""
    root = Path(DEFAULT_SAVE_ROOT) / label / "plans"
    if not root.is_dir():
        raise SystemExit(f"no saved run {root}")
    out = {}
    for path in sorted(root.glob("*.json")):
        # `<anchor>.<seq>.<shape>.json`; an anchor's name may hold a dot.
        anchor = path.name.rsplit(".", 3)[0]
        doc = json.loads(path.read_text())
        out.setdefault(anchor, []).append((doc["statement"], doc["plan"]))
    return out


def replay(args, anchors: list, label: str):
    """(facts the saved run saw, facts of its statements explained now),
    both in `collect`'s form."""
    saved = saved_run(label)
    then, now = {}, {}
    for anchor in anchors:
        name = anchor["name"]
        if name not in saved:
            then[name] = now[name] = {"error": f"not in the saved run {label}", "shapes": {}}
            continue
        then_shapes, now_shapes = {}, {}
        for stmt, plan in saved[name]:
            add_facts(then_shapes, stmt, facts_of(plan))
            if refuse_reason(stmt):  # never saved, but the gate is the gate
                continue
            try:
                add_facts(now_shapes, stmt, facts_of(explain_three_times(args.compose_dir, stmt)))
            except Exception as err:  # noqa: BLE001
                print(f"! {name} {ap.sha16(stmt['sql'])}: {err}"[:300], flush=True)
        finish_shapes(then_shapes)
        finish_shapes(now_shapes)
        then[name] = {"request": None, "shapes": then_shapes}
        now[name] = {"request": None, "shapes": now_shapes}
        print(f"  {name}: {len(saved[name])} statements replayed", flush=True)
    return then, now


def as_expectations(collected: dict) -> dict:
    return {"anchors": {a: {"shapes": got["shapes"]} for a, got in collected.items()},
            "known_violations": violations(collected)}


def cmd_replay(args, anchors, save_dir) -> int:
    """Same statements, the statistics of then and of now: every difference
    is drift."""
    then, now = replay(args, anchors, args.label)
    ran = [a for a in anchors if "error" not in now[a["name"]]]
    print(f"replayed {sum(len(now[a['name']]['shapes']) for a in ran)} (anchor, shape) pairs "
          f"of {args.label} under today's statistics")
    # The same statements on both sides: whatever differs moved with the
    # statistics (or the configuration), so every difference is drift.
    _, drift = compare(as_expectations(then), now, ran, args.label,
                       touched_tables(then, now))
    print(f"\n{drift} facts of {args.label}'s own statements differ under today's statistics"
          if drift else f"\nidentical: {args.label}'s statements plan as they did")
    return 3 if drift else 0


def check_against_baseline(args, anchors, save_dir) -> int:
    """Today's statements against the baseline's statements explained today:
    the same statistics on both sides."""
    _, base_now = replay(args, anchors, args.baseline)
    collected = collect(args, anchors, save_dir)
    regressions, _ = compare(as_expectations(base_now), collected, anchors,
                             f"{args.baseline} replayed now", set())
    print_times(collected)
    return verdict(regressions, 0, f"{args.baseline} replayed under today's statistics")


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
            e.setdefault("relations", set()).update(c["relations"])
            if g:
                e["relations"].update(g["relations"])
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
            e["relations"] = sorted(e.get("relations", []))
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
            out.extend(f"{anchor} {shape} ({e['label']}) {f}: {EXPECTED.name} {w.get(f)}, "
                       f"now {e['custom'][f]}" for f in STABLE if w.get(f) != e["custom"][f])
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


def generic_tables(collected: dict) -> set:
    return {t for got in collected.values() for e in got["shapes"].values()
            for t in e.get("relations", [])}


def generic_doc(args, anchors, collected) -> dict:
    return {
        "recorded": ap.utc_now(), "server": ap.server_identity(args),
        "index": ap.index_identity(args),
        "statistics": statistics(args.compose_dir, generic_tables(collected)),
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
    note_settings(args.compose_dir, expected, GENERIC_EXPECTED)
    collected = collect_generic(args, anchors, save_dir)
    then = expected.get("statistics")
    if then is None:
        print(f"{GENERIC_EXPECTED.name} records no statistics")
    else:
        print_statistics_changes(
            statistics_changes(then, statistics(args.compose_dir,
                                                 set(then) | generic_tables(collected))),
            f"{GENERIC_EXPECTED.name} was recorded ({expected['recorded']})")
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


def cmd_selftest(args, anchors, save_dir) -> int:
    """The facts on hand-made plans; needs no server."""
    def node(kind, *plans, **extra):
        return {"Node Type": kind, "Plans": list(plans), **extra}
    scan = node("Parallel Seq Scan", **{"Relation Name": "symbol_refs"})
    cases = [
        ("a Gather under a Limit", node("Limit", node("Gather", scan)),
         ["Gather <- Parallel Seq Scan on symbol_refs"]),
        ("a Gather deeper under a Limit", node("Limit", node("Nested Loop", node("Gather", scan),
                                                            node("Index Scan"))),
         ["Gather <- Parallel Seq Scan on symbol_refs"]),
        ("a Gather Merge under a Limit", node("Limit", node("Gather Merge", node("Sort", scan))),
         []),
        ("a Gather with no Limit above it", node("Hash Join", node("Gather", scan)), []),
        ("a Gather in an InitPlan of a Limit's subtree",
         node("Limit", node("Result", {**node("Gather", scan), "Parent Relationship": "InitPlan",
                                       "Subplan Name": "InitPlan 1"})), []),
        ("a Gather under a Limit inside a CTE",
         node("CTE Scan", {**node("Limit", node("Gather", scan)), "Parent Relationship": "InitPlan",
                           "Subplan Name": "CTE w"}, **{"CTE Name": "w"}),
         ["Gather <- Parallel Seq Scan on symbol_refs"]),
    ]
    failed = 0
    for name, plan, want in cases:
        got = facts_of({"Plan": plan})["gather"]
        ok = got == want
        failed += not ok
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {got}")
    return 1 if failed else 0


COMMANDS = {"selftest": cmd_selftest, "record": cmd_record, "check": cmd_check, "replay": cmd_replay,
            "generic-record": cmd_generic_record, "generic-check": cmd_generic_check}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_common_args(parser)
    parser.add_argument("cmd", choices=tuple(COMMANDS))
    parser.add_argument("label", nargs="?", default="",
                        help="replay: the label of a run saved with --save")
    parser.add_argument("--baseline", default="",
                        help="check: compare with the statements of the run saved as BASELINE, "
                             "explained now, instead of plans.expected.json")
    parser.add_argument("--anchors", default="", help="comma-separated anchor names (default all)")
    parser.add_argument("--save", default="",
                        help=f"keep every statement and its warm plan(s) under {DEFAULT_SAVE_ROOT}/<LABEL>/plans/ "
                             "(generic-*: <LABEL>/generic/)")
    args = parser.parse_args()
    ap.use_common_args(args)
    if args.cmd == "replay" and not args.label:
        parser.error("replay needs the LABEL of a run saved with --save")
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
