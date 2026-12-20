#!/usr/bin/env python3
"""The kernel answers: record the full warm answer of every corpus query,
and compare two recorded runs query by query.

    answers.py record <label> [--sets hot,set40] [--pause S] [--runs-dir DIR]
    answers.py compare <label-a> <label-b> [--runs-dir DIR] [--ignore-settings]
                       [--ignore-index] [--by-label] [--cold-threshold S]
                       [--respelled FILE]

`record` sends every query of `corpus/hot.txt` and `corpus/set40.txt`
(after `context project("<project>"); `) three times, one after the other, and
keeps the third answer (the full JSON of `POST /query`) and its time.  The
canonical hashes of all three answers are kept too: a query whose three
answers are not the same is UNSTABLE in that run (the open defect of capped
kernel queries answering differently from one run to the next), and
`compare` reports it as unstable, never as a difference.

`record` waits `--pause` seconds between two queries (not between the three
runs of one query), and gives each request the server's recorded query
timeout and a margin (`askl_perf.client_timeout_s`).  A request that fails
on the client's side (its timeout, a refused connection) is recorded as
status 0 with the error as its body.

`compare` prints, per query, "identical" or a readable diff of the full
answers (nodes, edges, containment, objects, warnings, cut flags).  Lists
are compared as multisets: their order is not compared.  A query that did
not answer 200 in a run is FAILED; a stable query whose answers differ and
are cut by a limit in both runs (`incomplete` or `edges_truncated`, in
either run either one) is "CAPPED, differs" (the cut reads keep whichever
rows the plan reached first).  Then, per run,
what it was recorded on, the totals of first and third runs, the first runs
above `--cold-threshold` and above half of the server's timeout, the
failed queries, and every warm time above 0.5 s and above 1 s.  Exit
status 1 when a stable query differs uncapped, is missing or failed, else
0.

`record` keeps the server's settings that change what is measured (result
cache size, trace log, query timeout, caps, start-up ANALYZE:
`askl_perf.SETTINGS`), read from the askld container by name.  `compare`
refuses (exit 2) two runs whose settings differ, or a run that does not
record them or could not read them (a remote server without
`--docker-context`), naming each setting and both values, unless
`--ignore-settings` is given.  It also refuses (exit
2) two runs of different index uploads (root layer hashes), or a run that
does not know its upload, unless `--ignore-index` is given: other data give
other answers.  After a reindex of the same sources the data are the same
and every id is new (an upload numbers its symbols, instances and objects
anew): `--by-label` compares such runs, a symbol by its label and type, an
object by its path, the ids left out.

A language unit that changes how a corpus line is spelled (unit L1c moved
the relationship word to the child) lists each respelled line in a file,
`set | old | new` per line (`corpus/respelled-l1c.txt`).  With `--respelled
FILE`, `compare` pairs the old line of run A with the new line of run B,
and compares their answers as it compares any other two, but for the query
text an answer quotes (a node's `query_statements`, the statements a
warning quotes between backticks, a warning's `location` and `line`): that is read
without the relationship words and the braces, which are what a respelling
moves.  A pair is counted as `respelled` beside its class.

What is sent in front of the corpus line changed with unit L2b (`context
project("linux"); ` where it was `project("linux") `): when the two runs
sent one line with different text in front of it, `compare` reads each
answer relative to the line (`relative_view`: the spans an answer quotes
shifted back by what was in front, a node's statements named by where they
start, and that text cut off the lines and quotations that begin with it),
and counts the pair as `another prefix` beside its class.

Runs live outside the repository (`--runs-dir`, default
`docs/consortium-query-algebra/perf-runs/` of the workspace): answers are
large and belong to one index upload.
"""

import argparse
import datetime
import json
import os
import sys
import time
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

def send(server: str, text: str):
    """(status, body, seconds) of one query; a request that fails on the
    client's side (its timeout, a refused connection) is status 0 with the
    error as its body, so the run goes on and says so."""
    start = time.monotonic()
    try:
        return ap.post_query(server, text)
    except Exception as err:  # noqa: BLE001 - recorded, not fatal
        return 0, f"client error: {type(err).__name__}: {err}".encode(), time.monotonic() - start


def cmd_record(args) -> int:
    run_dir = Path(args.runs_dir) / args.label
    if (run_dir / "run.json").exists():
        print(f"{run_dir} already holds a run; pick another label", file=sys.stderr)
        return 2
    (run_dir / "answers").mkdir(parents=True, exist_ok=True)
    server = ap.server_identity(args)
    client_timeout = ap.client_timeout_s(server.get("settings"))
    ap.set_http_timeout(client_timeout)
    meta = {"label": args.label, "started": ap.utc_now(),
            "server": server, "index": ap.index_identity(args),
            "runs_per_query": WARM_RUN, "kept_run": WARM_RUN,
            "pause_s": args.pause, "client_timeout_s": client_timeout, "queries": []}
    print(json.dumps({"server": meta["server"], "index": meta["index"],
                      "pause_s": args.pause, "client_timeout_s": client_timeout}, indent=1))
    first = True
    for set_name in args.sets.split(","):
        for n, query in enumerate(ap.read_queries(set_name)):
            if not first and args.pause > 0:
                time.sleep(args.pause)
            first = False
            text = ap.full_query(args.project, query)
            times, hashes, answer, body = [], [], None, b""
            earlier = {}
            for run in range(1, WARM_RUN + 1):
                status, body, secs = send(args.server, text)
                answer = parse_answer(status, body)
                times.append(round(secs, 4))
                hashes.append(answer_hash(answer))
                earlier[run] = body
            name = f"{Path(set_name).stem}-{n:02d}"
            (run_dir / "answers" / f"{name}.json").write_bytes(body)
            if len(set(hashes)) > 1:
                # Keep the other answers of an unstable query for diagnosis.
                for run in range(1, WARM_RUN):
                    if hashes[run - 1] != hashes[-1]:
                        (run_dir / "answers" / f"{name}.run{run}.json").write_bytes(earlier[run])
            entry = {"set": Path(set_name).stem, "n": n, "name": name, "query": query, "sent": text,
                     "status": answer.get("http_status", 200), "times_s": times,
                     "warm_s": times[-1], "hashes": hashes, "stable": len(set(hashes)) == 1,
                     "bytes": len(body)}
            meta["queries"].append(entry)
            flag = "" if entry["stable"] else "  UNSTABLE " + " ".join(hashes)
            print(f"{times[0]:7.3f}s {times[-1]:7.3f}s  {entry['status']}  {name}  "
                  f"{query}{flag}", flush=True)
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


def parse_utc(text):
    """A UTC time as docker (nanoseconds) and `utc_now` (microseconds)
    write it, or None."""
    if not isinstance(text, str) or not text.endswith("Z"):
        return None
    head, _, frac = text[:-1].partition(".")
    try:
        return datetime.datetime.strptime(f"{head}.{(frac + '000000')[:6]}",
                                          "%Y-%m-%dT%H:%M:%S.%f")
    except ValueError:
        return None


def recorded_on(run: dict) -> str:
    """Where and when a run was recorded: server URL, docker context and
    compose files, and how long after the server's start it began."""
    server = run["server"]
    dep = server.get("deployment")
    if dep is None:
        where = "deployment not recorded (the local daemon, before it was kept)"
    else:
        where = (f"context {dep.get('docker_context') or 'none (local daemon)'}, compose "
                 f"{','.join(dep.get('compose_files') or [])}")
    begun, started = parse_utc(run.get("started")), parse_utc(server.get("container_started"))
    if begun and started:
        when = f"run began {(begun - started).total_seconds():.0f} s after the server started"
    else:
        when = "server start not known"
    return f"{server.get('server')}, {where}; {when}"


def index_differences(a: dict, b: dict, a_label: str, b_label: str) -> list:
    """Why two runs' indexes are not the same data: their root layer hashes
    (the upload's content) differ, or a run does not know its own."""
    ha, hb = a.get("root_layer_hash"), b.get("root_layer_hash")
    out = [f"{label} does not know its index upload (no root layer hash)"
           for label, h in ((a_label, ha), (b_label, hb)) if not h]
    if ha and hb and ha != hb:
        out.append(f"root layer hash: {a_label} {ha}, {b_label} {hb}")
    return out


RELATIONSHIP_WORDS = ("has", "refs", "declares", "holds", "calls", "writes", "takes", "reads")


def read_respelled(path):
    """{(set, old line): new line} from a respelling file (`set | old |
    new`; `#` comments and blank lines skipped)."""
    pairs = {}
    for line in Path(path).read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts = [p.strip() for p in line.split(" | ")]
        if len(parts) != 3:
            raise SystemExit(f"{path}: not `set | old | new`: {line}")
        pairs[(parts[0], parts[1])] = parts[2]
    return pairs


def without_moved_words(text: str) -> str:
    """Query text without the relationship words, the braces and the blanks:
    what a respelling of the word's place leaves the same."""
    tokens = text.replace("{", " ").replace("}", " ").split()
    return "".join(t for t in tokens if t not in RELATIONSHIP_WORDS)


def respelled_view(answer):
    """The answer with the query text it quotes read by `without_moved_words`
    (a node's statements, the statements a warning quotes between backticks)
    and the warnings' places in the query left out."""
    if not isinstance(answer, dict):
        return answer
    view = json.loads(json.dumps(answer))
    for node in view.get("nodes") or []:
        if "query_statements" in node:
            node["query_statements"] = [without_moved_words(s.get("text", ""))
                                        for s in node["query_statements"]]
    for warning in view.get("warnings") or []:
        for place in ("location", "line_col"):
            warning.pop(place, None)
        if isinstance(warning.get("line"), str):
            warning["line"] = without_moved_words(warning["line"])
        if isinstance(warning.get("message"), str):
            parts = warning["message"].split("`")
            warning["message"] = "`".join(
                without_moved_words(p) if i % 2 else p for i, p in enumerate(parts))
    return view


def relative_view(answer, prefix: str):
    """The answer as if its query had been sent without `prefix` in front:
    the spans it quotes (where a node's `query_statements` start, a
    warning's `location` and `line_col` on the first line) shifted back by
    the prefix's length, and the prefix cut off the warning lines and the
    quotations of a warning message that begin with it."""
    if not isinstance(answer, dict) or not prefix:
        return answer
    n = len(prefix)
    cut = lambda text: text[n:] if isinstance(text, str) and text.startswith(prefix) else text
    view = json.loads(json.dumps(answer))
    for node in view.get("nodes") or []:
        # A statement is named by where it starts.  Its end and its text are
        # left out: a prefix written as the first statement's words was part
        # of them (`project("linux") { "x" }` quotes `project("linux")`, the
        # words before its braces), and a `context` line in front is not.
        node["query_statements"] = [{"start": max(st.get("start", 0) - n, 0)}
                                    for st in node.get("query_statements") or []]
    for warning in view.get("warnings") or []:
        span = (warning.get("location") or {}).get("Span")
        if isinstance(span, list) and len(span) == 2:
            warning["location"]["Span"] = [max(span[0] - n, 0), span[1] - n]
        line_col = (warning.get("line_col") or {}).get("Span")
        if isinstance(line_col, list):
            warning["line_col"]["Span"] = [[line, max(col - n, 1)] if line == 1 else [line, col]
                                           for line, col in line_col]
        warning["line"] = cut(warning.get("line"))
        if isinstance(warning.get("message"), str):
            parts = warning["message"].split("`")
            warning["message"] = "`".join(cut(p) if i % 2 else p for i, p in enumerate(parts))
    return view


def label_view(answer):
    """The answer as it reads without its ids: what two uploads of the same
    sources answer alike.  An upload numbers its symbols, instances and
    objects anew, so across a reindex no id of one run means anything in the
    other.  A symbol is named by its label and type, an object by its path;
    the ids themselves (a node's, an instance's, an edge's ends, the
    project's) are left out.  Two symbols of one label and type are one
    name with two entries."""
    if not isinstance(answer, dict) or "nodes" not in answer:
        return answer
    name = {n.get("id"): f"{n.get('label')} ({n.get('symbol_type')})"
            for n in answer.get("nodes") or []}
    path = {o.get("object_id"): o.get("path") for o in answer.get("objects") or []}
    named = lambda symbol: name.get(symbol, "(a symbol the answer does not list)")
    at = lambda obj: path.get(obj, "(an object the answer does not list)")
    view = {k: v for k, v in answer.items()
            if k not in ("nodes", "edges", "has_edges", "objects", "edges_truncated")}
    view["nodes"] = []
    for n in answer.get("nodes") or []:
        node = {k: v for k, v in n.items() if k not in ("id", "symbol_instances")}
        node["id"] = named(n.get("id"))
        node["symbol_instances"] = [
            dict({k: v for k, v in i.items()
                  if k not in ("id", "symbol", "object_id", "project_id")},
                 object=at(i.get("object_id")))
            for i in n.get("symbol_instances") or []]
        view["nodes"].append(node)
    view["edges"] = [
        dict({k: v for k, v in e.items() if k not in ("from", "to", "from_objects")},
             **{"from": named(e.get("from")), "to": named(e.get("to")),
                "from_objects": sorted(at(o) for o in e.get("from_objects") or [])})
        for e in answer.get("edges") or []]
    view["has_edges"] = [
        {"id": f"{named(h.get('parent'))} has {named(h.get('child'))}",
         "parent": named(h.get("parent")), "child": named(h.get("child"))}
        for h in answer.get("has_edges") or []]
    view["objects"] = [{"object_id": o.get("path"), "path": o.get("path")}
                       for o in answer.get("objects") or []]
    if "edges_truncated" in answer:
        view["edges_truncated"] = sorted(named(i) for i in answer.get("edges_truncated") or [])
    return view


def sent_prefix(q) -> str:
    """What was sent in front of the corpus line, or '' when the record has
    no `sent` that ends with it."""
    sent = q.get("sent")
    if not isinstance(sent, str) or not sent.endswith(q["query"]):
        return ""
    return sent[: len(sent) - len(q["query"])]


def capped(answer) -> bool:
    """A limit cut a read of the answer: while it was computed
    (`incomplete`, the server's own flag, set with its "at least N … in"
    warning), or under a node whose edges are paged (`edges_truncated` not
    empty: the occurrences it shows are those a cut read returned).  The cut
    reads are unordered, so another start may keep other rows.  `truncated`
    alone is not this: every symbol was found and the first are shown."""
    if not isinstance(answer, dict):
        return False
    return answer.get("incomplete") is True or bool(answer.get("edges_truncated"))


def failed(q: dict) -> bool:
    return q["status"] != 200


def timing_report(label: str, run: dict, cold_threshold: float) -> list:
    """Per run: the totals of first (cold) and third (warm) runs, the first
    runs above the threshold and above half of the server's timeout, and
    the queries that did not answer 200."""
    qs = run["queries"]
    out = [f"\n{label}: {recorded_on(run)}",
           f"{label}: {len(qs)} queries, first runs {sum(q['times_s'][0] for q in qs):.3f} s, "
           f"third runs {sum(q['times_s'][-1] for q in qs):.3f} s"]

    def listing(title, chosen):
        out.append(f"{label}: {title}: {len(chosen)}")
        for q in sorted(chosen, key=lambda q: -q["times_s"][0]):
            out.append(f"  {q['times_s'][0]:7.3f}s  {q['status']}  {q['set']}: {q['query']}")

    listing(f"first run above {cold_threshold} s",
            [q for q in qs if q["times_s"][0] > cold_threshold])
    timeout = ap.query_timeout_s(run["server"].get("settings"))
    if timeout is None:
        out.append(f"{label}: first run near the timeout: timeout not known")
    else:
        listing(f"first run above half of the timeout ({timeout / 2} s of {timeout} s)",
                [q for q in qs if q["times_s"][0] > timeout / 2])
    listing("failed (status not 200)", [q for q in qs if failed(q)])
    return out


def cmd_compare(args) -> int:
    a, b = load_run(args.runs_dir, args.a), load_run(args.runs_dir, args.b)
    same_build = (a["server"].get("container_image_id")
                  and a["server"].get("container_image_id") == b["server"].get("container_image_id"))
    for name, run in (("A", a), ("B", b)):
        label = args.a if name == "A" else args.b
        print(f"{name} = {label}: image {run['server'].get('container_image_id', '?')[:19]} "
              f"{run['server'].get('image_tags')}, index {run['index'].get('project_id')}/"
              f"{(run['index'].get('root_layer_hash') or '?')[:12]}, {run['started']}")
        print(f"    {recorded_on(run)}")
    differ = ap.settings_differences(a["server"], b["server"], f"A ({args.a})", f"B ({args.b})")
    for line in differ:
        print(f"SETTINGS {line}")
    if differ and not args.ignore_settings:
        print("not compared: the two runs' servers ran with other settings, or a run does not "
              "say which (a warm time under the result cache is several times shorter and its "
              "answers do not show the instability; see perf/README.md); pass "
              "--ignore-settings to compare anyway", file=sys.stderr)
        return 2
    index_differ = index_differences(a["index"], b["index"], f"A ({args.a})", f"B ({args.b})")
    for line in index_differ:
        print(f"INDEX {line}")
    by_label = getattr(args, "by_label", False)
    if index_differ and not (args.ignore_index or by_label):
        print("not compared: the two runs are not known to be of the same index upload, and "
              "other data give other answers. After a reindex of the same sources, pass "
              "--by-label: an upload numbers everything anew, and the answers are then "
              "compared by labels and paths. --ignore-index compares the ids as they are",
              file=sys.stderr)
        return 2
    if by_label:
        print("NOTE: compared by labels and paths; ids are left out (--by-label)")
    # Two runs of one build on other data differ by the data.
    same_build = same_build and not index_differ
    if same_build:
        print("NOTE: both runs are of the same build: a difference is between the two runs "
              "(another server start, other statistics), not a change of the code")
    respelled = read_respelled(args.respelled) if getattr(args, "respelled", None) else {}
    qa = {(q["set"], respelled.get((q["set"], q["query"]), q["query"])): q
          for q in a["queries"]}
    qb = {(q["set"], q["query"]): q for q in b["queries"]}
    paired = {(s, new) for (s, _), new in respelled.items()}
    counts = Counter()
    for key in list(qa) + [k for k in qb if k not in qa]:
        x, y = qa.get(key), qb.get(key)
        label = f"{key[0]}: {key[1]}"
        if x is None or y is None:
            counts["missing"] += 1
            print(f"MISSING in {'A' if x is None else 'B'}  {label}")
            continue
        unstable = [r for r, q in (("A", x), ("B", y)) if not q["stable"]]
        if key in paired and x["query"] != y["query"]:
            counts["respelled"] += 1
            label = f"{key[0]}: {x['query']}  ->  {y['query']}"
            # Compared, and a difference printed, as the respelled view.
            x = dict(x, answer=respelled_view(x["answer"]))
            y = dict(y, answer=respelled_view(y["answer"]))
        if by_label:
            x = dict(x, answer=label_view(x["answer"]))
            y = dict(y, answer=label_view(y["answer"]))
        px, py = sent_prefix(x), sent_prefix(y)
        if px != py:
            counts["prefix"] += 1
            x = dict(x, answer=relative_view(x["answer"], px))
            y = dict(y, answer=relative_view(y["answer"], py))
        same = answer_hash(x["answer"]) == answer_hash(y["answer"])
        if failed(x) or failed(y):
            counts["failed"] += 1
            which = [(r, q) for r, q in (("A", x), ("B", y)) if failed(q)]
            print("FAILED in " + " and ".join(f"{r} (HTTP {q['status']})" for r, q in which)
                  + f"  {label}")
            for r, q in which:
                print(f"    {r}: {short(q['answer'].get('body', ''), 200)}")
        elif unstable:
            counts["unstable"] += 1
            print(f"UNSTABLE ({', '.join(f'{r} runs: ' + ' '.join(q['hashes']) for r, q in (('A', x), ('B', y)) if not q['stable'])}; "
                  f"kept answers {'equal' if same else 'differ'})  {label}")
        elif same:
            counts["identical"] += 1
            if args.verbose:
                print(f"identical  {label}")
        elif capped(x["answer"]) and capped(y["answer"]):
            counts["capped"] += 1
            print(f"CAPPED, differs (cut by a limit in both runs; cut reads are unordered)  "
                  f"{label}")
            if args.verbose:
                print("\n".join(diff_answers(x["answer"], y["answer"])))
        elif same_build:
            # Each run's three answers agreed; the two runs do not.  Not the
            # instability within a run that UNSTABLE names.
            counts["between_runs"] += 1
            print(f"DIFFERS BETWEEN THE RUNS (same build; within each run the three answers "
                  f"agreed)  {label}")
            print("\n".join(diff_answers(x["answer"], y["answer"])))
        else:
            counts["different"] += 1
            print(f"DIFFERENT  {label}")
            print("\n".join(diff_answers(x["answer"], y["answer"])))
    print(f"\n{counts['identical']} identical, {counts['different']} different, "
          f"{counts['capped']} capped (differs), {counts['unstable']} unstable, "
          + (f"{counts['between_runs']} differing between the runs of one build, "
             if same_build else "")
          + f"{counts['failed']} failed, {counts['missing']} missing"
          + (f"; {counts['respelled']} respelled" if respelled else "")
          + (f"; {counts['prefix']} sent with another prefix (compared relative to the "
             f"query)" if counts["prefix"] else ""))
    if counts["different"] == 0 and counts["missing"] == 0 and counts["failed"] == 0:
        print("identical" + (" (but for the unstable and capped queries above)"
                             if counts["unstable"] or counts["capped"]
                             or counts["between_runs"] else ""))
    for run_label, run in ((args.a, a), (args.b, b)):
        print("\n".join(timing_report(run_label, run, args.cold_threshold)))
        for bound in (1.0, 0.5):
            slow = [q for q in run["queries"] if q["warm_s"] > bound
                    and (bound == 1.0 or q["warm_s"] <= 1.0)]
            print(f"\n{run_label}: warm time above {bound} s"
                  + ("" if bound == 1.0 else " (and at most 1 s)") + f": {len(slow)}")
            for q in sorted(slow, key=lambda q: -q["warm_s"]):
                print(f"  {q['warm_s']:7.3f}s  {q['set']}: {q['query']}")
    return 1 if counts["different"] or counts["missing"] or counts["failed"] else 0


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
                     help="seconds to wait between two queries (default %(default)s; "
                          "use one on production)")
    cmp_ = sub.add_parser("compare", help="compare two runs")
    cmp_.add_argument("a")
    cmp_.add_argument("b")
    cmp_.add_argument("-v", "--verbose", action="store_true", help="list identical queries too")
    cmp_.add_argument("--ignore-settings", action="store_true",
                      help="compare even when the runs' server settings differ or are not known")
    cmp_.add_argument("--ignore-index", action="store_true",
                      help="compare even when the runs are of other index uploads or one "
                           "does not know its upload")
    cmp_.add_argument("--by-label", action="store_true",
                      help="compare across a reindex: symbols by label and type, objects by "
                           "path, ids left out (implies comparing other index uploads)")
    cmp_.add_argument("--respelled", metavar="FILE",
                      help="pair the old spelling of each listed line in A with its new "
                           "spelling in B (`set | old | new`)")
    cmp_.add_argument("--cold-threshold", type=float, default=5.0,
                      help="list the queries whose first run took longer (default %(default)s s)")
    args = parser.parse_args()
    ap.use_common_args(args)
    return cmd_record(args) if args.cmd == "record" else cmd_compare(args)


if __name__ == "__main__":
    sys.exit(main())
