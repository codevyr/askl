"""Shared plumbing of the kernel checks (`answers.py`, `plans.py`).

Standard library only.  Every parameter has a default for the dev layout
(the `compose` checkout beside this repository) and can be overridden by a
flag or an environment variable:

    --server       ASKL_PERF_SERVER    http://localhost:3002
    --compose-dir  ASKL_PERF_COMPOSE   ../compose beside this repository
    --project      ASKL_PERF_PROJECT   linux
    --db-user      ASKL_PERF_DB_USER   postgres (use a read-only role: README)
    --docker-context ASKL_PERF_DOCKER_CONTEXT  none: the local daemon
    --compose-files  ASKL_PERF_COMPOSE_FILES   compose.yaml,compose.dev.yaml

The docker context and the compose files are the deployment: every docker
and compose call goes through them (`docker [--context C] compose -f F ...`,
`docker [--context C] inspect ...`), so a production deployment is
`--docker-context codevyr --compose-files compose.yaml` (README, "A
production baseline").
"""

import argparse
import datetime
import hashlib
import json
import os
import subprocess
import sys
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
# The role psql runs as.  The default keeps the old behaviour; a role that
# cannot write (README, "Safety") is what the tools should run as.
DEFAULT_DB_USER = "postgres"
DB_USER = os.environ.get("ASKL_PERF_DB_USER", DEFAULT_DB_USER)

# What the server's SQL trace log lines start with (askld
# `sql_trace_log.rs`, `LINE_TAG`).
TRACE_TAG = "ASKL_SQL_TRACE "

# Client-side bound on one request when the server's own timeout is not
# known (`client_timeout_s`); a request is never retried.
DEFAULT_HTTP_TIMEOUT_S = 200
HTTP_TIMEOUT_S = DEFAULT_HTTP_TIMEOUT_S
# What the client waits beyond the server's timeout: the server answers 504
# at its timeout, and the answer still has to be written and travel.
HTTP_TIMEOUT_MARGIN_S = 30
# `askld serve --query-timeout`'s default (`askld/src/bin/askld/args.rs`),
# what a server that does not set ASKL_QUERY_TIMEOUT runs with.
SERVER_DEFAULT_QUERY_TIMEOUT_S = 5

# The deployment: which docker daemon (a docker context; None is the local
# daemon as `docker` finds it) and which compose files, in the compose
# directory.  Set by `use_common_args` (`--docker-context`,
# `--compose-files`).
DEFAULT_COMPOSE_FILES = ("compose.yaml", "compose.dev.yaml")
DOCKER_CONTEXT = None
COMPOSE_FILES = list(DEFAULT_COMPOSE_FILES)


def add_common_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--server", default=os.environ.get("ASKL_PERF_SERVER", DEFAULT_SERVER),
                        help="askld base URL (default %(default)s)")
    parser.add_argument("--compose-dir", default=os.environ.get("ASKL_PERF_COMPOSE", DEFAULT_COMPOSE),
                        help="directory of the compose deployment (default %(default)s)")
    parser.add_argument("--project", default=os.environ.get("ASKL_PERF_PROJECT", DEFAULT_PROJECT),
                        help="project a `context` line in front of every query holds (default %(default)s)")
    parser.add_argument("--db-user", default=DB_USER,
                        help="role psql runs as; use a read-only one, see README "
                             "(default %(default)s, ASKL_PERF_DB_USER)")
    parser.add_argument("--docker-context", default=os.environ.get("ASKL_PERF_DOCKER_CONTEXT"),
                        help="docker context every docker and compose call goes through "
                             "(default: none, the local daemon; ASKL_PERF_DOCKER_CONTEXT)")
    parser.add_argument("--compose-files",
                        default=os.environ.get("ASKL_PERF_COMPOSE_FILES",
                                               ",".join(DEFAULT_COMPOSE_FILES)),
                        help="comma-separated compose files, in the compose directory "
                             "(default %(default)s; production: compose.yaml; "
                             "ASKL_PERF_COMPOSE_FILES)")


def set_db_user(user: str) -> None:
    """The role every psql session runs as (`--db-user`)."""
    global DB_USER, _WARNED_SUPERUSER
    if not user or not all(c.isalnum() or c == "_" for c in user):
        raise ValueError(f"odd database role {user!r}")
    DB_USER, _WARNED_SUPERUSER = user, False


def _plain_word(text) -> bool:
    """A docker context or compose file name that cannot be read as an
    option or split: letters, digits, `.`, `_`, `-`, `/`, not starting with
    `-`."""
    return (isinstance(text, str) and bool(text) and not text.startswith("-")
            and all(c.isalnum() or c in "._-/" for c in text))


def set_deployment(docker_context, compose_files) -> None:
    """The deployment every docker and compose call goes through."""
    global DOCKER_CONTEXT, COMPOSE_FILES
    if docker_context is not None and not _plain_word(docker_context):
        raise ValueError(f"odd docker context {docker_context!r}")
    files = list(compose_files)
    if not files or not all(_plain_word(f) for f in files):
        raise ValueError(f"odd compose files {compose_files!r}")
    DOCKER_CONTEXT, COMPOSE_FILES = docker_context, files


def deployment() -> dict:
    return {"docker_context": DOCKER_CONTEXT, "compose_files": list(COMPOSE_FILES)}


def use_common_args(args) -> None:
    """Apply the common arguments that are process state (the role, the
    deployment)."""
    set_db_user(args.db_user)
    set_deployment(args.docker_context or None,
                   [f for f in args.compose_files.split(",") if f])


def query_timeout_s(settings):
    """The server's query timeout in seconds, from its recorded settings:
    ASKL_QUERY_TIMEOUT when set, the server's default when unset and no
    `--query-timeout` flag beats it, else None (not known)."""
    if not isinstance(settings, dict):
        return None
    value = settings.get("ASKL_QUERY_TIMEOUT")
    flags = settings.get("command_flags")
    if isinstance(flags, list) and "--query-timeout" in flags:
        return None
    if isinstance(value, str) and value.isdigit():
        return int(value)
    if value == UNSET and isinstance(flags, list):
        return SERVER_DEFAULT_QUERY_TIMEOUT_S
    return None


def client_timeout_s(settings) -> int:
    """How long the client waits for one answer: the server's timeout and a
    margin, so the client never gives up before the server answers; the old
    constant when the server's timeout is not known."""
    server = query_timeout_s(settings)
    return DEFAULT_HTTP_TIMEOUT_S if server is None else server + HTTP_TIMEOUT_MARGIN_S


def set_http_timeout(seconds) -> None:
    global HTTP_TIMEOUT_S
    HTTP_TIMEOUT_S = seconds


def read_queries(name: str) -> list:
    """The queries of `corpus/<name>.txt`, or of the file `name` when it
    holds a `/`: one per line, '#' comments and blank lines skipped."""
    path = Path(name) if "/" in name else CORPUS / f"{name}.txt"
    out = []
    for line in path.read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        out.append(line)
    return out


def full_query(project: str, query: str) -> str:
    """What is sent: a `context` line that holds the project for every
    statement of the query, then the query.  (The old scripts wrote the
    project on the query's first statement, which reached its braces when a
    statement's words still carried, and never a second statement.)"""
    return f'context project("{project}"); {query}'


def sha16(text: str) -> str:
    """A read shape's identity: the first 16 hex digits of the SHA-256 of
    its SQL text, as `askld/src/golden.rs` names it."""
    return hashlib.sha256(text.encode()).hexdigest()[:16]


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


# ---------------------------------------------------------------------------
# HTTP
# ---------------------------------------------------------------------------

def http_headers(server: str, method: str, path: str, body: bytes = None):
    """(status, body bytes, seconds, response headers with lower-case
    names).  Errors with a status are answers too."""
    req = urllib.request.Request(server.rstrip("/") + path, data=body, method=method,
                                 headers={"Content-Type": "text/plain"})
    start = time.monotonic()
    try:
        with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_S) as resp:
            data = resp.read()
            status = resp.status
            headers = resp.headers
    except urllib.error.HTTPError as err:
        data = err.read()
        status = err.code
        headers = err.headers
    return (status, data, time.monotonic() - start,
            {k.lower(): v for k, v in (headers or {}).items()})


def http(server: str, method: str, path: str, body: bytes = None):
    """(status, body bytes, seconds).  Errors with a status are answers too."""
    return http_headers(server, method, path, body)[:3]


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

def docker_argv(*args) -> list:
    """`docker [--context C] <args>`: the deployment's daemon."""
    context = ["--context", DOCKER_CONTEXT] if DOCKER_CONTEXT else []
    return ["docker", *context, *args]


def docker(*args, timeout: int = 120) -> bytes:
    """`docker [--context C] <args>` (only `inspect` and `image inspect` are
    called), its standard output; raises on a failure or after `timeout`
    seconds (a remote daemon is reached over ssh)."""
    return subprocess.run(docker_argv(*args), stdout=subprocess.PIPE, check=True,
                          timeout=timeout).stdout


def compose(compose_dir: str, *args, stdin: bytes = None, timeout: int = 120) -> bytes:
    """`docker [--context C] compose -f F ... <args>` in the compose
    directory.  Only `ps`, `logs` and `exec -T db psql` are ever called."""
    files = [x for f in COMPOSE_FILES for x in ("-f", f)]
    proc = subprocess.run(docker_argv("compose", *files, *args), cwd=compose_dir, input=stdin,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
    if proc.returncode != 0:
        raise RuntimeError(f"docker compose {' '.join(args[:3])}: {proc.stderr.decode()[-500:]}")
    return proc.stdout


def askld_container(compose_dir: str):
    """The askld container's id, or None (no compose deployment to ask, or
    no askld running)."""
    try:
        cid = compose(compose_dir, "ps", "-q", "askld").decode().split()
    except Exception:  # noqa: BLE001 - no compose deployment to ask
        return None
    return cid[0] if cid else None


# The server's settings that change what the checks measure, by the
# environment variable that sets them (`askld/src/bin/askld/args.rs`): the
# result cache (a warm run served from it is several times faster and hides
# the capped answers' instability), the trace log (every request writes its
# statements), the query timeout (what times out), the caps (what is cut,
# hence the answers and the statements) and the start-up ANALYZE (the
# plans).  Read by name only: the container's environment also holds tokens.
SETTINGS = ("ASKL_SQL_CACHE_BYTES", "ASKL_SQL_TRACE_LOG", "ASKL_QUERY_TIMEOUT",
            "ASKL_MAX_RESULT_SYMBOLS", "ASKL_PROBE_CAP", "ASKL_LISTING_CAP",
            "ASKL_BOOT_ANALYZE")
UNSET, UNKNOWN = "unset", "unknown"


def server_settings(compose_dir: str, cid: str = None) -> dict:
    """Per SETTINGS variable its value in the askld container's environment,
    "unset" when the container does not set it (the server's default
    applies), and under `command_flags` the names of the flags on its
    command line (never their values: a flag beats the variable, and a
    value may be a password).  Every value is "unknown" when there is no
    container to ask (a remote server read without its docker context, or
    none running).  The docker template prints only the named variables:
    nothing else of the environment leaves docker."""
    unknown = {**{name: UNKNOWN for name in SETTINGS}, "command_flags": UNKNOWN}
    cid = cid or askld_container(compose_dir)
    if not cid:
        return unknown
    wanted = " ".join(f'(eq (index (split . "=") 0) "{name}")' for name in SETTINGS)
    env_fmt = "{{range .Config.Env}}{{if or " + wanted + "}}{{println .}}{{end}}{{end}}"
    flags_fmt = ('{{range .Args}}{{if eq (printf "%.2s" .) "--"}}'
                 '{{println (index (split . "=") 0)}}{{end}}{{end}}')
    try:
        env = docker("inspect", "--format", env_fmt, cid).decode()
        flags = docker("inspect", "--format", flags_fmt, cid).decode()
    except Exception:  # noqa: BLE001
        return unknown
    out = {name: UNSET for name in SETTINGS}
    for line in env.splitlines():
        name, _, value = line.partition("=")
        if name in out:  # the template's filter, once more
            out[name] = value
    out["command_flags"] = sorted({f for f in flags.splitlines() if f.startswith("--")})
    return out


def settings_differences(a: dict, b: dict, a_label: str = "A", b_label: str = "B") -> list:
    """Why two runs' servers cannot be compared: one line per setting whose
    values differ, or that a run does not record or could not read; empty
    when every setting is known and the same.  `a`, `b` are the runs'
    `server` records."""
    out = []
    sa, sb = a.get("settings"), b.get("settings")
    for label, s in ((a_label, sa), (b_label, sb)):
        if s is None:
            out.append(f"{label} does not record the server's settings (recorded before they "
                       f"were kept)")
    if sa is None or sb is None:
        return out
    for name in sorted(set(sa) | set(sb)):
        va, vb = sa.get(name, "not recorded"), sb.get(name, "not recorded")
        if va != vb:
            out.append(f"{name}: {a_label} {va}, {b_label} {vb}")
        elif va == UNKNOWN:
            out.append(f"{name}: unknown in both runs (no container to ask)")
    return out


def server_identity(args) -> dict:
    """What the server says it is, which deployment it was read through
    (docker context, compose files), which image its container runs and
    when it started, and the settings it runs with (`server_settings`)."""
    out = {"server": args.server, "deployment": {**deployment(), "compose_dir": args.compose_dir}}
    cid = askld_container(args.compose_dir)
    out["settings"] = server_settings(args.compose_dir, cid)
    try:
        status, data, _ = http(args.server, "GET", "/version")
        out["version"] = data.decode().strip() if status == 200 else f"HTTP {status}"
    except Exception as err:  # noqa: BLE001 - recorded, not fatal
        out["version"] = f"unavailable: {err}"
    if cid is None:
        out["container"] = "unavailable: no askld container in the deployment"
        return out
    try:
        fmt = "{{.Image}}\t{{.Config.Image}}\t{{.State.StartedAt}}"
        image, name, started = docker("inspect", "--format", fmt, cid).decode().strip().split("\t")
        tags = docker("image", "inspect", "--format", "{{json .RepoTags}}", image).decode()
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
_WARNED_SUPERUSER = False


def warn_if_superuser() -> None:
    global _WARNED_SUPERUSER
    if DB_USER == DEFAULT_DB_USER and not _WARNED_SUPERUSER:
        _WARNED_SUPERUSER = True
        print(f"WARNING: psql runs as {DB_USER!r}, a superuser: the read-only transaction is "
              "the only thing between a statement and the database.  Create a read-only role "
              "(perf/README.md, \"Safety\") and pass --db-user or ASKL_PERF_DB_USER.",
              file=sys.stderr, flush=True)


def psql_session(compose_dir: str, body: str, timeout: int = 600) -> str:
    """Run `body` in ONE read-only transaction that is rolled back, with a
    statement timeout: the only way this package talks to Postgres.  psql
    runs as `DB_USER` (`--db-user`) and stops at the first error
    (ON_ERROR_STOP: psql exits, the session ends and with it the
    transaction).  `standard_conforming_strings` is set on so a backslash in
    a quoted literal is a character, for the server and for psql's own
    lexer alike (psql reads the setting before each line)."""
    warn_if_superuser()
    script = ("\\set ON_ERROR_STOP 1\n"
              "BEGIN READ ONLY;\n"
              "SET LOCAL standard_conforming_strings = on;\n"
              f"SET LOCAL statement_timeout = '{STATEMENT_TIMEOUT}';\n"
              f"{body}\n"
              "ROLLBACK;\n")
    out = compose(compose_dir, "exec", "-T", "db", "psql", "-X", "-q", "-A", "-t",
                  "-v", "ON_ERROR_STOP=1", "-U", DB_USER, "-d", "askl",
                  stdin=script.encode(), timeout=timeout)
    return out.decode()


def psql_rows(compose_dir: str, select: str) -> list:
    """Rows of one SELECT, as lists of strings (no value may hold '|')."""
    text = psql_session(compose_dir, select + ";")
    return [line.split("|") for line in text.splitlines() if line]


# ---------------------------------------------------------------------------
# The server's SQL trace log
# ---------------------------------------------------------------------------

# The keys of the two kinds of line `sql_trace_log.rs` writes, with the
# types their values must have (`None`: JSON null allowed).
NUMBER = (int, float)
HEAD_KEYS = {"request": int, "endpoint": str, "text": str, "elapsed_ms": NUMBER,
             "statements": int}
STATEMENT_KEYS = {"request": int, "seq": int, "path": str, "branch": (str, None),
                  "outcome": (str, None), "sent": bool, "limit": (int, None),
                  "ordered": (bool, None), "rows": (int, None), "cut": (str, None),
                  "time_us": (int, None), "sql": str, "binds": list}
# What a statement line of a server from before the times (P2) lacks: its
# lines are still read, with `time_us` None.
OPTIONAL_STATEMENT_KEYS = ("time_us",)
TRACE_PATHS = {"cached_read", "direct_load", "layer_populate", "fetch_more"}


def _has_type(value, want) -> bool:
    wants = want if isinstance(want, tuple) else (want,)
    for w in wants:
        if w is None and value is None:
            return True
        # JSON true/false are Python bools, which are ints too.
        if w is not None and isinstance(value, w) and (w is bool or not isinstance(value, bool)):
            return True
    return False


def _exactly(obj, keys: dict) -> bool:
    return (isinstance(obj, dict) and set(obj) == set(keys)
            and all(_has_type(obj[k], t) for k, t in keys.items()))


def trace_record(raw: str):
    """("head" | "statement", object) when the log line IS a line the
    server's trace module wrote, else None.  That module writes straight to
    standard error, with no logger prefix (`docker compose logs
    --no-log-prefix` shows it as is), so its lines START with the tag; a line
    of another module that holds the tag elsewhere (a client's string in its
    message) is not one.  The JSON must have exactly the keys and types the
    module writes (a statement line of a server from before the times may
    lack `time_us`, which is then None)."""
    if not raw.startswith(TRACE_TAG):
        return None
    try:
        obj = json.loads(raw[len(TRACE_TAG):])
    except ValueError:
        return None
    if _exactly(obj, HEAD_KEYS):
        return "head", obj
    if isinstance(obj, dict) and "seq" in obj:
        obj = {k: None for k in OPTIONAL_STATEMENT_KEYS if k not in obj} | obj
    if (_exactly(obj, STATEMENT_KEYS) and obj["path"] in TRACE_PATHS
            and all(_exactly(b, {"type": str, "value": str}) for b in obj["binds"])):
        return "statement", obj
    return None


def _scan(log_text: str):
    """(every block with the statement lines that reached the log, the
    numbers of requests whose statement lines came without their head
    line, the count of damaged trace lines).  A statement line counts only
    as the next statement of the block before it (same request, `seq` in
    order).  Lines are split at newlines only, as the log is: a client's
    text may hold any other line separator (U+2028, NEL ...), and serde_json
    writes some of them as they are."""
    blocks, current, headless, damaged = [], None, set(), 0
    for raw in log_text.split("\n"):
        if not raw.startswith(TRACE_TAG):
            continue
        record = trace_record(raw)
        if record is None:
            # Only the trace module starts a line with the tag (README,
            # "Safety"): a line that does and is not one of its records was
            # cut or mangled on its way to the log.
            damaged += 1
            continue
        kind, obj = record
        if kind == "head":
            current = {"head": obj, "statements": []}
            blocks.append(current)
        elif (current is not None and obj["request"] == current["head"]["request"]
              and obj["seq"] == len(current["statements"])):
            current["statements"].append(obj)
        elif current is not None and obj["request"] != current["head"]["request"]:
            # Before the first head the window may have opened inside a
            # block (`--since`); after it, a statement line of another
            # request than the block before it lost its head.
            headless.add(obj["request"])
    return blocks, headless, damaged


def complete(block: dict) -> bool:
    return len(block["statements"]) == block["head"]["statements"]


def trace_scan(log_text: str):
    """(the complete request blocks of a stretch of the server's log, in log
    order: {"head": {...}, "statements": [...]}; what the stretch shows was
    lost on the way to the log, one line each).  The head line of a block
    says how many statement lines follow, and requests are numbered one
    after the other from the server's start, every one logged, so the log
    shows a loss as: a block with fewer statement lines than its head says,
    statement lines without their head, a request number missing between
    two that are there, a trace line that does not parse.  A whole block
    lost after the last one the stretch holds does not show."""
    blocks, headless, damaged = _scan(log_text)
    return [b for b in blocks if complete(b)], _losses(blocks, headless, damaged)


def _losses(blocks: list, headless: set, damaged: int) -> list:
    losses = [f"request {b['head']['request']}: {len(b['statements'])} of "
              f"{b['head']['statements']} statement lines"
              for b in blocks if not complete(b)]
    losses += [f"request {n}: statement lines without their head line"
               for n in sorted(headless)]
    seen = {b["head"]["request"] for b in blocks} | headless
    if seen:
        missing = sorted(set(range(min(seen), max(seen) + 1)) - seen)
        if missing:
            losses.append(f"requests {', '.join(map(str, missing[:20]))}"
                          f"{' ...' if len(missing) > 20 else ''}: no line at all "
                          f"({len(missing)} requests)")
    if damaged:
        losses.append(f"{damaged} damaged trace lines (cut or split on the way to the log)")
    return losses


def trace_blocks(log_text: str) -> list:
    """The complete request blocks of a stretch of the server's log
    (`trace_scan`); a block whose statement lines are not all present is
    left out."""
    return trace_scan(log_text)[0]


# The response header that names the request's block in the trace log
# (`sql_trace_log.rs`, `REQUEST_HEADER`), sent when the log is on.
TRACE_REQUEST_HEADER = "x-askl-trace-request"
LOSS_HINT = ("the server's log driver dropped lines (journald rate-limits: "
             "`journalctl | grep Suppressed`); run the server with the log driver of the "
             "trace overlays (perf/compose.sql-trace.yaml, perf/compose.cache-classes.yaml) "
             "and repeat")


def trace_number(headers: dict):
    """The request number the server sent back (`TRACE_REQUEST_HEADER`), or
    None (the trace log is off, or a server from before the header)."""
    value = (headers or {}).get(TRACE_REQUEST_HEADER)
    return int(value) if value is not None and value.isdigit() else None


def server_log_since(compose_dir: str, since: str) -> str:
    return compose(compose_dir, "logs", "--no-color", "--no-log-prefix", "--since", since,
                   "askld", timeout=300).decode(errors="replace")


def traced_request(compose_dir: str, since: str, endpoint: str, text: str, wait_s: float = 10.0,
                   request: int = None):
    """The block of one request in the server log since `since`: the block
    numbered `request` when the server named it (`trace_number`), else the
    last complete block for this endpoint and request text.  Raises when
    the block did not reach the log whole: when the numbered block is
    incomplete or missing, and, without a number, when the stretch of log
    shows any loss (the last block might then be an earlier run's).  Also
    raises when the server logs no trace (the variable is off)."""
    deadline = time.monotonic() + wait_s
    while True:
        blocks, headless, damaged = _scan(server_log_since(compose_dir, since))
        losses = _losses(blocks, headless, damaged)
        if request is not None:
            mine = [b for b in blocks if b["head"]["request"] == request]
            if mine and complete(mine[0]):
                if (mine[0]["head"]["endpoint"], mine[0]["head"]["text"]) != (endpoint, text):
                    raise RuntimeError(f"the trace block of request {request} is not of "
                                       f"{endpoint} {text!r}")
                if losses:
                    print(f"WARNING: request {request}'s trace block is whole, but other "
                          f"trace lines were lost ({'; '.join(losses)}): {LOSS_HINT}",
                          file=sys.stderr, flush=True)
                return mine[0]
        else:
            ok = [b for b in blocks if complete(b) and b["head"]["endpoint"] == endpoint
                  and b["head"]["text"] == text]
            if ok and not losses:
                return ok[-1]
        if time.monotonic() > deadline:
            break
        time.sleep(0.5)
    if request is not None:
        if mine:
            raise RuntimeError(
                f"the trace block of request {request} ({endpoint} {text!r}) is incomplete: "
                f"{len(mine[0]['statements'])} of {mine[0]['head']['statements']} statement "
                f"lines in the log: {LOSS_HINT}")
        if request in headless or losses:
            raise RuntimeError(f"the trace block of request {request} ({endpoint} {text!r}) "
                               f"is not whole in the log ({'; '.join(losses)}): {LOSS_HINT}")
    elif losses:
        raise RuntimeError(f"trace lines were lost in the server log since {since} "
                           f"({'; '.join(losses)}): {LOSS_HINT}")
    raise RuntimeError(
        f"no {TRACE_TAG.strip()} block for {endpoint} {text!r}"
        + (f" (request {request})" if request is not None else "")
        + f" in the server log since {since}: is the server running with "
        f"ASKL_SQL_TRACE_LOG=1 (perf/compose.sql-trace.yaml)?"
        + (f" Or {LOSS_HINT}" if request is not None else ""))
