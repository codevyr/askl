"""Shared plumbing of the kernel checks (`answers.py`, `plans.py`).

Standard library only.  Every parameter has a default for the dev layout
(the `compose` checkout beside this repository) and can be overridden by a
flag or an environment variable:

    --server       ASKL_PERF_SERVER    http://localhost:3002
    --compose-dir  ASKL_PERF_COMPOSE   ../compose beside this repository
    --project      ASKL_PERF_PROJECT   linux
"""

import argparse
import datetime
import hashlib
import json
import os
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
CORPUS = HERE / "corpus"

DEFAULT_SERVER = "http://localhost:3002"
# The directory that holds this repository and its neighbours (`compose`,
# `docs`).
WORKSPACE = HERE.parent.parent
DEFAULT_COMPOSE = str(WORKSPACE / "compose")
DEFAULT_PROJECT = "linux"

# What the server's SQL trace log lines start with (askld
# `sql_trace_log.rs`, `LINE_TAG`).
TRACE_TAG = "ASKL_SQL_TRACE "

# Client-side bound on one request.  Dev runs ASKL_QUERY_TIMEOUT=120; a
# request is never retried.
HTTP_TIMEOUT_S = 200


def add_common_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--server", default=os.environ.get("ASKL_PERF_SERVER", DEFAULT_SERVER),
                        help="askld base URL (default %(default)s)")
    parser.add_argument("--compose-dir", default=os.environ.get("ASKL_PERF_COMPOSE", DEFAULT_COMPOSE),
                        help="directory of the compose deployment (default %(default)s)")
    parser.add_argument("--project", default=os.environ.get("ASKL_PERF_PROJECT", DEFAULT_PROJECT),
                        help="project every query is prefixed with (default %(default)s)")


def read_queries(name: str) -> list:
    """The queries of `corpus/<name>.txt`: one per line, '#' comments and
    blank lines skipped."""
    path = CORPUS / f"{name}.txt"
    out = []
    for line in path.read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        out.append(line)
    return out


def full_query(project: str, query: str) -> str:
    """What is sent: the query prefixed with its project, as the old
    scripts did."""
    return f'project("{project}") {query}'


def sha16(text: str) -> str:
    """A read shape's identity: the first 16 hex digits of the SHA-256 of
    its SQL text, as `askld/src/golden.rs` names it."""
    return hashlib.sha256(text.encode()).hexdigest()[:16]


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


# ---------------------------------------------------------------------------
# HTTP
# ---------------------------------------------------------------------------

def http(server: str, method: str, path: str, body: bytes = None):
    """(status, body bytes, seconds).  Errors with a status are answers too."""
    req = urllib.request.Request(server.rstrip("/") + path, data=body, method=method,
                                 headers={"Content-Type": "text/plain"})
    start = time.monotonic()
    try:
        with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_S) as resp:
            data = resp.read()
            status = resp.status
    except urllib.error.HTTPError as err:
        data = err.read()
        status = err.code
    return status, data, time.monotonic() - start


def post_query(server: str, text: str):
    return http(server, "POST", "/query", text.encode())


def get_json(server: str, path: str):
    status, data, _ = http(server, "GET", path)
    if status != 200:
        raise RuntimeError(f"GET {path}: HTTP {status}: {data[:200]!r}")
    return json.loads(data)


# ---------------------------------------------------------------------------
# The deployment: docker compose in the compose directory, read only
# ---------------------------------------------------------------------------

def compose(compose_dir: str, *args, stdin: bytes = None, timeout: int = 120) -> bytes:
    """`docker compose <args>` in the compose directory.  Only `ps`, `logs`
    and `exec -T db psql` are ever called."""
    proc = subprocess.run(["docker", "compose", *args], cwd=compose_dir, input=stdin,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    if proc.returncode != 0:
        raise RuntimeError(f"docker compose {' '.join(args[:3])}: {proc.stderr.decode()[-500:]}")
    return proc.stdout


def server_identity(args) -> dict:
    """What the server says it is, and which image its container runs."""
    out = {"server": args.server}
    try:
        status, data, _ = http(args.server, "GET", "/version")
        out["version"] = data.decode().strip() if status == 200 else f"HTTP {status}"
    except Exception as err:  # noqa: BLE001 - recorded, not fatal
        out["version"] = f"unavailable: {err}"
    try:
        cid = compose(args.compose_dir, "ps", "-q", "askld").decode().split()
        if cid:
            fmt = "{{.Image}}\t{{.Config.Image}}\t{{.State.StartedAt}}"
            image, name, started = subprocess.run(
                ["docker", "inspect", "--format", fmt, cid[0]],
                stdout=subprocess.PIPE, check=True).stdout.decode().strip().split("\t")
            tags = subprocess.run(["docker", "image", "inspect", "--format",
                                   "{{json .RepoTags}}", image],
                                  stdout=subprocess.PIPE, check=True).stdout.decode()
            out.update({"container_image_id": image, "container_image": name,
                        "container_started": started, "image_tags": json.loads(tags)})
    except Exception as err:  # noqa: BLE001
        out["container"] = f"unavailable: {err}"
    return out


def index_identity(args) -> dict:
    """What identifies the project's upload: its id, its root layer and that
    layer's content hash, its counts.  The index keeps no upload time."""
    projects = get_json(args.server, "/v1/index/projects")
    match = [p for p in projects if p.get("project_name") == args.project]
    if not match:
        raise RuntimeError(f"no project {args.project!r} on {args.server}")
    pid = match[0]["id"]
    details = get_json(args.server, f"/v1/index/projects/{pid}")
    out = {"project": args.project, "project_id": pid,
           "root_path": details.get("root_path"),
           "upload_status": details.get("upload_status"),
           "file_count": details.get("file_count"),
           "symbol_count": details.get("symbol_count")}
    try:
        rows = psql_rows(args.compose_dir,
                         "SELECT p.root_layer_id, encode(l.hash, 'hex') FROM index.projects p "
                         f"JOIN index.layers l ON l.id = p.root_layer_id WHERE p.id = {int(pid)}")
        if rows:
            out["root_layer_id"], out["root_layer_hash"] = rows[0][0], rows[0][1]
    except Exception as err:  # noqa: BLE001
        out["root_layer"] = f"unavailable: {err}"
    return out


# ---------------------------------------------------------------------------
# psql, read only
# ---------------------------------------------------------------------------

STATEMENT_TIMEOUT = "30s"


def psql_session(compose_dir: str, body: str, timeout: int = 600) -> str:
    """Run `body` in ONE read-only transaction that is rolled back, with a
    statement timeout: the only way this package talks to Postgres.  psql
    stops at the first error, which ends the session and with it the
    transaction."""
    script = ("\\set ON_ERROR_STOP 1\n"
              "BEGIN READ ONLY;\n"
              f"SET LOCAL statement_timeout = '{STATEMENT_TIMEOUT}';\n"
              f"{body}\n"
              "ROLLBACK;\n")
    out = compose(compose_dir, "exec", "-T", "db", "psql", "-X", "-q", "-A", "-t",
                  "-v", "ON_ERROR_STOP=1", "-U", "postgres", "-d", "askl",
                  stdin=script.encode(), timeout=timeout)
    return out.decode()


def psql_rows(compose_dir: str, select: str) -> list:
    """Rows of one SELECT, as lists of strings (no value may hold '|')."""
    text = psql_session(compose_dir, select + ";")
    return [line.split("|") for line in text.splitlines() if line]


# ---------------------------------------------------------------------------
# The server's SQL trace log
# ---------------------------------------------------------------------------

def trace_blocks(log_text: str) -> list:
    """Every request block in a stretch of the server's log: a list of
    {"head": {...}, "statements": [...]}, in log order.  A block whose
    statement lines are not all present is dropped."""
    blocks, current = [], None
    for raw in log_text.splitlines():
        at = raw.find(TRACE_TAG)
        if at < 0:
            continue
        obj = json.loads(raw[at + len(TRACE_TAG):])
        if "seq" not in obj:
            current = {"head": obj, "statements": []}
            blocks.append(current)
        elif current is not None and obj.get("request") == current["head"]["request"]:
            current["statements"].append(obj)
    return [b for b in blocks if len(b["statements"]) == b["head"]["statements"]]


def server_log_since(compose_dir: str, since: str) -> str:
    return compose(compose_dir, "logs", "--no-color", "--no-log-prefix", "--since", since,
                   "askld", timeout=300).decode(errors="replace")


def traced_request(compose_dir: str, since: str, endpoint: str, text: str, wait_s: float = 10.0):
    """The last block logged since `since` for this endpoint and request
    text.  Raises when the server logs no trace (the variable is off)."""
    deadline = time.monotonic() + wait_s
    while True:
        blocks = [b for b in trace_blocks(server_log_since(compose_dir, since))
                  if b["head"]["endpoint"] == endpoint and b["head"]["text"] == text]
        if blocks:
            return blocks[-1]
        if time.monotonic() > deadline:
            raise RuntimeError(
                f"no {TRACE_TAG.strip()} block for {endpoint} {text!r} in the server log since "
                f"{since}: is the server running with ASKL_SQL_TRACE_LOG=1 "
                f"(perf/compose.sql-trace.yaml)?")
        time.sleep(0.5)
