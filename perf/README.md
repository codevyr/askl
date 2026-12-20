# The kernel checks

Two checks every unit of the query-algebra roadmap runs against the Linux
kernel index on the dev deployment, expecting "identical" for a refactoring:

| Check | Command | Compares |
|---|---|---|
| answers | `answers.py record <label>`, then `answers.py compare <a> <b>` | the full warm answer of 73 queries |
| plans | `plans.py check` (and `plans.py record` to rewrite the expectations) | stable facts of the plans of every read the engine sends for the 40 anchors of `corpus/anchors.txt` |
| generic plans | `plans.py generic-check` (and `generic-record`) | the same reads' generic plans against their custom plans, and whether `auto` would switch to them |
| cache classes | `cache_classes.py run <label>` | statements, hits and misses of the hot batch per cache key class, as it is and under an ephemeral chain |

And one tool that compares nothing, for finding where a query's time goes:

| Tool | Command | Prints |
|---|---|---|
| statement times | `timings.py query '<query>'`, `timings.py set <name>` | the warm request's statements, slowest first, with rows, cut mark, cache branch, shape and label (below) |

Standard-library Python 3 only.  **Not part of CI**: both need the kernel
index on a running server, and the plans check needs its database.

Parameters, by flag (before the sub-command) or environment, with the dev
defaults:

| Flag | Environment | Default |
|---|---|---|
| `--server` | `ASKL_PERF_SERVER` | `http://localhost:3002` |
| `--compose-dir` | `ASKL_PERF_COMPOSE` | `../compose` beside this repository |
| `--project` | `ASKL_PERF_PROJECT` | `linux` |
| `--db-user` | `ASKL_PERF_DB_USER` | `postgres` (use a read-only role: see "Safety" below) |
| `--docker-context` | `ASKL_PERF_DOCKER_CONTEXT` | none: the local daemon |
| `--compose-files` | `ASKL_PERF_COMPOSE_FILES` | `compose.yaml,compose.dev.yaml` (production: `compose.yaml`) |
| `--runs-dir` (answers) | `ASKL_PERF_RUNS` | `../docs/consortium-query-algebra/perf-runs` beside this repository |

Every query is sent as `context project("<project>"); <query>`: one
`context` line in front of the query holds the project for every statement
of it, at every depth (`askl_perf.full_query`).

The docker context and the compose files are the **deployment**: every
docker and compose call of the tools goes through them, as `docker
[--context C] compose -f F ...` from the compose directory and `docker
[--context C] inspect ...`, so the server's identity, its settings and the
index identity are read from that deployment (`askl_perf.py`, `compose`,
`docker`).  `--docker-context default` addresses the local daemon too.

## The queries (`corpus/`)

- `hot.txt`: the hot-query batch, 33 queries, verbatim from the old
  `batch.sh`.
- `set40.txt`: the 40-query set, verbatim from the old `ab.sh` (its `$B`
  expanded to `/linux/drivers/char/ipmi/bt-bmc.c`).
- `anchors.txt`: the plan corpus's anchors (below).

## Answers

```sh
cd perf
python3 answers.py record n5-tip              # about 2 minutes on dev
python3 answers.py compare deployed-before-n5 n5-tip
```

`record` sends every query three times in a row and keeps the third answer
(`POST /query`, the full JSON: nodes with their instances, edges,
containment, objects, warnings, the cut flags `truncated`,
`edges_truncated`, `instances_truncated`) and its time, in
`<runs-dir>/<label>/answers/`, with `run.json` holding, per query, the three
times and the canonical hashes of the three answers, and for the run the
server's identity (`/version`, the container's image id and its tags, when
the container started, and its settings: below), the index's identity
(project id, root layer id and its content hash, file and symbol counts;
the index keeps no upload time) and the date.  Runs are kept outside the
repository: answers are large and belong to one index upload.

`compare` prints per query "identical" (with `-v`) or a readable diff, a
summary line, and then for each run: where it was recorded (server URL,
docker context, compose files) and how long after the server's start it
began; the total of first runs (cold) and of third runs (warm); the
queries whose first run took longer than `--cold-threshold` (default 5 s)
and longer than half of the server's recorded `ASKL_QUERY_TIMEOUT` (or
"timeout not known"); the queries that failed; every warm time above 1 s
and between 0.5 and 1 s.  It exits 1 when a stable query differs (not
capped: below), is missing from a run or failed in one, and 2 when it
refuses to compare (below).

`record --pause S` waits S seconds between two queries (never between the
three runs of one query: they measure the first run and the repeats).
Each request waits for the server's recorded query timeout plus 30 s
(`client_timeout_s`; 200 s when the timeout is not known), so the client
does not give up before the server answers.  A request that fails on the
client's side (its timeout, a refused connection) is kept as status 0 with
the error as its body; one the server refuses or times out keeps its status
(504 for the server's timeout).  `run.json` records the pause and the
client timeout.

### The server's settings

A run is a measurement of a server **and its settings**.  The runs
`c1b-base` and `c1b-tip` (2026-11-30) were taken with the SQL result cache
on (the cache-classes overlay): 3.5 s warm in total and no unstable query,
where every plain run is about 15 s with 2 to 5 unstable; compared with a
plain run they look like a regression that is not there.  So `record` keeps,
under `server.settings` in `run.json`, the variables that change what is
measured (`SETTINGS` in `askl_perf.py`): `ASKL_SQL_CACHE_BYTES`,
`ASKL_SQL_TRACE_LOG`, `ASKL_QUERY_TIMEOUT`, the caps
`ASKL_MAX_RESULT_SYMBOLS`, `ASKL_PROBE_CAP`, `ASKL_LISTING_CAP`, and
`ASKL_BOOT_ANALYZE`, and the names (never the values) of the flags on the
server's command line (`command_flags`: a flag beats its variable).  They
are read from the `askld` container with a `docker inspect` template that
prints only those variables: nothing else of its environment, which holds
tokens, leaves docker.  A variable the container does not set is `unset`
(the server's default applies); every value is `unknown` when there is no
container to ask (a remote server read without its `--docker-context`).

`compare` refuses (exit 2) two runs whose settings differ, naming each
setting and both values, and a run that does not record them (every run
before 2026-12-01) or could not read them (`unknown`), unless
`--ignore-settings` is given; with it the differences are still printed.

The same `server.settings` is written by `plans.py record` and
`generic-record` into the expectations and by `cache_classes.py run` into
its `run.json`.  `plans.py check` and `generic-check` only print a `NOTE`
when the settings differ from the expectations': their facts are the plans
psql gives for the logged statements, which the result cache and the
timeout do not change, and a cap that changes the statements shows as new
and gone shapes.  `cache_classes.py` compares nothing across runs and checks
by itself that the cache answers.  A `plans.py --save` run keeps statements
and their plans only; `replay` and `check --baseline` explain those
statements again with psql, which no server setting reaches, so it records
no settings.

What it compares, and what it cannot tell:

- The full answer, canonicalised only by sorting: every list is compared as
  a multiset, every object by its keys.  **Order is not compared.**
- **Unstable queries.**  Some capped kernel queries do not answer the same
  twice from the same build (an open defect; `"printk" { }` was the first
  seen).  `record` detects it itself: a query whose three answers are not
  all the same is marked unstable in the run, and `compare` reports it as
  UNSTABLE, never as a difference.  Between two runs from the same image a
  whole answer that differs is not a change of the code either: `compare`
  lists it as DIFFERS BETWEEN THE RUNS (each run's three answers agreed; the
  two runs, of another server start, do not) and counts it apart.
  Instability that does not show within three runs of one build is reported
  as a difference when the builds are two.
- **Across a reindex.**  An upload numbers its symbols, instances and objects
  anew, so two runs of different uploads share no id and `compare` refuses
  them.  `--by-label` compares them all the same when the sources are the
  same: a symbol by its label and type, an object by its path, the ids left
  out.
- A capped count is never a measurement: the answers are compared, not
  their counts.
- "Warm" is the third of three runs in a row.  Dev runs with
  `ASKL_SQL_CACHE_BYTES=0`, so nothing is served from the engine's result
  cache: warm means the page cache and Postgres buffers, plus the ephemeral
  layers the first run populated (the second and third find them).  A
  timing is one request on a shared machine, not a benchmark.
- **Failed queries.**  A query whose kept answer is not status 200 in a run
  is reported as `FAILED in A (HTTP 504)` (or B, or both) with the body,
  never as a difference, and fails the comparison: nothing shows its
  answer is the same.
- **Capped answers.**  The rule: a stable query whose kept answers differ
  and are cut by a limit in **both** runs is reported as `CAPPED, differs`
  and does not fail the comparison (`-v` prints its diff).  An answer is
  cut when it carries `incomplete: true` or a non-empty `edges_truncated`
  (either one in either run).  `incomplete` is the
  server's own flag (`askld/src/bin/askld/api/types.rs`,
  `Graph::incomplete`, set together with the "at least N symbols in ...:
  the read that found them stopped at its limit" warning): a limit cut a read while the
  answer was computed, and cut reads are unordered by decision, so another
  server start may keep other rows (p1-plain against p2-plain: `{ "printk"
  }`, `{ { "kfree" } }`, each stable within its run).  `edges_truncated` (a
  node's edges are paged) carries no warning, but what the node shows comes
  from a read cut the same way: in `mod("amdgpu") { { "spinlock_t" } }` the
  paged node shows the about 10,000 occurrences its cut read returned, 7,886
  of one edge in one run and 7,770 in the other
  (`remote-0.5.0-rc3-after-deploy` against `remote-0.5.0-rc4-after-deploy`,
  no warning in either).  `truncated` alone is not this: every symbol was
  found and the first are shown.  A difference under it, or a cut answer in
  one run only, is still DIFFERENT.
- **The index.**  Two runs of different index uploads are different data:
  `compare` refuses (exit 2) runs whose root layer hashes differ, or a run
  that does not know its root layer (its psql read failed), naming both,
  unless `--ignore-index` is given (the difference is still printed).  The
  project id is not compared: the same upload has another id on another
  deployment.
- **Respelled lines.**  A language unit that changes how a corpus line is
  spelled lists the line in a file, `set | old | new` per line
  (`corpus/respelled-l1c.txt`: unit L1c moved the relationship word to the
  child, `S W { C }` became `S { W C }`).  `compare --respelled FILE` pairs
  the old line of run A with the new line of run B; the pair is compared as
  any other two answers, but for the query text an answer quotes (a node's
  `query_statements`, the statements a warning quotes between backticks, a
  warning's place in the query and the query line it carries), which is
  read without the relationship words, the braces and the blanks.  A line that is not in the file is
  compared by its text, as always.
- **Another prefix.**  What is sent in front of a corpus line is recorded
  with it (`sent`).  When two runs sent one line behind different text
  (`project("linux") ` before unit L2b, `context project("linux"); ` after),
  `compare` reads both answers relative to the line: the spans they quote
  shifted back by what was in front, a node's statements named by where
  they start, and that text cut off the lines and quotations that begin
  with it.  The pair is counted as `sent with another prefix`.

## A production baseline

After the deploy of 2026-12-01 the first runs of heavy kernel queries on
production took 3 to 26 s (its server times out at 30 s) and repeats 0.3 to
1.5 s, and nothing recorded before the deploy said whether that was new.  A
baseline is therefore recorded **per release**: right after the deploy
(cold: the server just started, its result cache is empty, the database's
pages are cold) and again later (warm), labelled by release and state:

```sh
cd perf
python3 answers.py --server https://api.codevyr.com \
  --docker-context codevyr --compose-files compose.yaml \
  record prod-0.5.0-rc1-cold --pause 2
# later, after other traffic has warmed it:
python3 answers.py --server https://api.codevyr.com \
  --docker-context codevyr --compose-files compose.yaml \
  record prod-0.5.0-rc1-warm --pause 2
python3 answers.py compare prod-0.5.0-rc1-cold prod-0.5.0-rc2-cold
```

(The environment works as well: `ASKL_PERF_SERVER`,
`ASKL_PERF_DOCKER_CONTEXT=codevyr`, `ASKL_PERF_COMPOSE_FILES=compose.yaml`;
`--compose-dir` is the local compose checkout, as for `make deploy`.)

What it sends where:

- **To the server, over HTTPS** (public endpoints, no token):
  `GET /version`, `GET /v1/index/projects`, `GET /v1/index/projects/<id>`,
  then for each of the 73 queries `POST /query` three times in a row, one
  query at a time, the pause between two queries.
- **To the production docker daemon** (`docker --context codevyr`, over
  ssh), six commands, once per run, before the first query:
  1. `docker --context codevyr compose -f compose.yaml ps -q askld`
  2. `docker --context codevyr inspect --format '<template printing only the
     7 SETTINGS variables>' <askld container>`
  3. `docker --context codevyr inspect --format '<template printing the names
     of the "--" flags of its command line>' <askld container>`
  4. `docker --context codevyr inspect --format
     '{{.Image}}\t{{.Config.Image}}\t{{.State.StartedAt}}' <askld container>`
  5. `docker --context codevyr image inspect --format '{{json .RepoTags}}'
     <image id>`
  6. `docker --context codevyr compose -f compose.yaml exec -T db psql -X -q
     -A -t -v ON_ERROR_STOP=1 -U <db user> -d askl`, its input one read-only
     transaction that is rolled back (`BEGIN READ ONLY`, a 30 s statement
     timeout, `SELECT p.root_layer_id, encode(l.hash, 'hex') FROM
     index.projects p JOIN index.layers l ON l.id = p.root_layer_id WHERE
     p.id = <id>`, `ROLLBACK`).

  Nothing else: no `logs`, no `up`, no restart, no other statement.
  `compare` runs locally on the stored runs.

What the production server is, for reading its numbers: it runs with the
result cache on (`ASKL_SQL_CACHE_BYTES` unset: 256 MB), so the second and
third runs of a query are mostly cache hits and the informative time is the
**first** run after a server start, together with whether the database's
pages were warm: the cold record right after a deploy, the warm one later,
and `run began N s after the server started` in `compare` says which.  Its
settings differ from dev's (cache, `ASKL_QUERY_TIMEOUT=30`), so `compare`
refuses a production run against a dev run unless `--ignore-settings` is
given, and refuses two runs of different uploads unless `--ignore-index`.
The host is small (4 vCPU, 8 GB, a 26 GB database): use a pause, never two
records at once.

## Statement times

Needs a server that logs its SQL trace (`ASKL_SQL_TRACE_LOG=1`, the overlay
of "Plans" below):

```sh
python3 timings.py query 'macro { "task_struct" }'   # every statement
python3 timings.py set hot                           # the 10 slowest of each query
python3 timings.py --top 3 set set40
```

Each query is sent three times in a row, as `answers.py` does, and the
third (warm) request's block is read from the log by the number the server
sends back (`x-askl-trace-request`; a block that did not reach the log whole
is an error, as for `plans.py`).  Its statements are printed slowest first:
the time the engine waited for each in milliseconds (`time_us` in the log),
the rows it returned and its limit (for a read that can be cut), its cut
mark, its path, its cache branch and whether the result cache answered it,
its shape and the label `plans.py` guesses for it.  The head line says the
request's wall time (the server's `elapsed_ms`) and what its statements
took summed: statements of one request run concurrently, so the sum is more
than the wall time when they overlap.  On 2026-12-01, on the dev server
(plain cache settings, trace overlay), `macro { "task_struct" }`:

```text
request 2: 879.4 ms wall, 82 statements, 879.598 ms summed (they may overlap)
        ms    rows   limit  cut        path            cache             shape             label
   294.934      13    1001  -          cached_read     persistent miss   60d5b6099201ae33  parents read
   290.785       0    1001  -          cached_read     persistent miss   91ac3221dcf563fa  parents read
   246.960       1    1001  -          cached_read     plain miss        35848900ba2df71b  probe roles
     5.163      13    1001  -          cached_read     persistent miss   17adc25f033687c1  parents read
   ...
```

What a time is: the engine's wait for that statement, from the call on a
connection already in hand to its rows (for a cached read from the cache
lookup, so a hit is near zero; the wait for a pooled connection is not
counted), on one request on a shared machine.  It is not Postgres'
execution time and not a benchmark; the plan of a slow statement is the
next question (`plans.py`, or `EXPLAIN (ANALYZE, BUFFERS)` with the binds
the log holds).  `POST /query?format=explain` prints the same times beside
each read, with the statement each was issued for, and ends with the
request's time and its five slowest reads (`askld/src/explain.rs`): one
request, no log needed.

## Plans

Needs a server that logs its SQL trace (`ASKL_SQL_TRACE_LOG=1`, see below):

```sh
cd ../../compose                              # from askl/perf
docker compose -f compose.yaml -f compose.dev.yaml \
  -f ../askl/perf/compose.sql-trace.yaml \
  up -d --no-deps askld
cd ../askl/perf
python3 plans.py check                        # about 2 minutes
python3 plans.py check --anchors parents-kfree,children-mm --save mylabel
# and back to the plain deployment:
cd ../../compose
docker compose -f compose.yaml -f compose.dev.yaml up -d --no-deps askld
```

For each anchor the tool sends the request three times, takes the third
request's statements from the server's log (`docker compose logs askld`),
and runs `EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)` three times on each read
with its binds (`PREPARE` with the logged types, `EXECUTE` with the logged
values), keeping the third plan.  A read shape is the hash of its SQL text,
as `askld/src/golden.rs` names it; the label beside it (`parents read`,
`instance ids`, ...) is a guess from the text, for the reader only.  Facts
per (anchor, shape), the union over the shape's statements in the request
(at most 5 distinct bind sets per shape are explained, the first by their
text, so the choice does not depend on the order statements were issued in):

| Fact | What | Asserted |
|---|---|---|
| `driver` | the plan's leftmost leaf (for a CTE scan, the CTE's leftmost leaf too) | equal to the expectation |
| `scans` | every scan node: kind, index, relation | equal |
| `ctes` | the CTEs evaluated as their own plan (the `MATERIALIZED` fences) | equal |
| `blocking` | a Sort, hashed or plain Aggregate, hashed SetOp, Hash or Materialize under a `Limit` (not inside an InitPlan or SubPlan, which is evaluated by itself), with at least 10,000 input rows | none, unless known |
| `heap` | an Index Only Scan with more heap fetches than max(100, 1% of its rows) | none, unless known |
| `gather` | a parallel `Gather` (not `Gather Merge`) under a `Limit` (not inside an InitPlan or SubPlan): the `Limit` keeps whichever rows the workers hand up first, so a cut read planned so returns another subset each run | none, unless known |

The warm execution time of each statement is printed (`SLOW` above
500 ms) and never compared.  `record` rewrites `plans.expected.json`; what
violates the last three facts at record time is written down there under
`known_violations`, so that `check` fails only on a NEW violation, and says
when a known one went away.  `check` also fails on a changed fact, a new
shape and a shape gone.  `--anchors a,b` restricts either mode (a partial
`record` keeps the other anchors' expectations, and is refused when the
statistics changed since they were recorded).  `plans.py selftest` checks
the `gather` fact on hand-made plans (no server).

### Statistics: drift or regression

A plan is a function of the statement, its binds, the configuration and the
planner's statistics.  **The server re-analyses at every start**
(`ASKL_BOOT_ANALYZE=force`, the default, `askld/src/bin/askld/server.rs`
`run_boot_analyze`), and `ANALYZE` samples rows at random, so two starts of
the same build on the same data plan with different statistics, and some
plans flip.  `record` therefore writes, under `statistics`, for every table
the explained plans read: `reltuples` and `relpages` (`pg_class`),
`last_analyze` and `last_autoanalyze` (`pg_stat_user_tables`; the start-up
pass counts as `last_analyze`), and `pg_stats_md5`, a digest of the table's
`pg_stats` rows (what the planner estimates from).  `check` first prints
whether they are still the same, then every changed fact as

- `CHANGED ... [same statistics]`: no table the shape's plans read was
  re-analysed since `record`.  This is a regression to look at (exit 1).
- `DRIFT ... [statistics of t changed]`: a table the plans read has other
  planner statistics (`reltuples`, `relpages` or `pg_stats` rows; a new
  `last_analyze` alone is printed but does not count): it was
  re-analysed.  The plan moved with the statistics; nothing says the code
  did (exit 3 when every difference is drift).

New and gone shapes are always regressions: the shapes are SQL texts.

To compare a candidate with a baseline honestly, both must be planned under
the same statistics, and a deploy restarts the server, which re-analyses.
So:

```sh
python3 plans.py record --save base      # on the baseline, before the deploy
# deploy the candidate (one restart, new statistics)
python3 plans.py check --baseline base   # the candidate's statements against the
                                         # baseline's statements, both explained now
python3 plans.py replay base             # optional: how far the baseline's own
                                         # statements drifted with the restart
```

`replay LABEL` explains the statements a `--save LABEL` run kept, with their
binds, under today's statistics, and compares their facts with those the run
saw: the same statements under two sets of statistics, so every difference
it prints is drift.  `check --baseline LABEL` compares today's statements
with LABEL's statements explained today (the known violations are LABEL's
replayed): what is left is the candidate's.  A plain `check` against the
checked-in expectations after a restart is only meaningful where it says
`same statistics`.  Statements whose binds hold ephemeral layer ids can only
be replayed while those layers exist (the server drops layers idle for an
hour); the anchors have none.

The anchors (`corpus/anchors.txt`) are around `vfs_read`, `kfree`,
`mutex_lock`, `u32`, `fs.h` and `dir("mm")`, chosen so that each read is
seen below and above the read cap (1000), below and above the leaf limit
(100 symbols per command), and on a small and a huge anchor; five of them
follow a query with the "load more" request a client would send next,
which between them reach all eight pagination reads of `references.rs`.
The which-relate ask and the probe walk are only sent when both sides are
above the read cap, so they are reached through `mod("amdgpu")` (a small
module, `mod("bt-bmc") { "kfree" }`, shows the other side: no ask is sent).

What it cannot tell:

- A shape the anchors do not reach is not checked.  The expectations of
  2026-12-01 (recorded again with the indexes
  `symbol_instances_object_dfs_span_idx` and
  `symbol_instances_symbol_type_layer_idx`, whose names the scans carry, on
  the 2026-11-29 upload): 69 shapes over 31 anchors, 392 (anchor, shape)
  pairs, 25 known violations; no plain `symbol_refs` children read (children are read
  through the `referenced` CTE).
- **The expectations are SQL texts**: a unit that changes the text of the
  reads (C0 changed almost every one) leaves every changed read as a new
  shape and its old text as a gone one (541 on main before the record of
  2026-12-01).  Such a unit records the expectations again (`record`, and
  `generic-record`) on its own build, after its `check --baseline` has
  shown the plans are fine, and says so.

- Only statements on a read path (`cached_read`, `direct_load`,
  `fetch_more`) are explained: the reads inside a layer's populate
  transaction are not (`EXPLAIN ANALYZE` executes its statement, and those
  belong to a transaction that writes).
- A plan of a prepared statement explained fresh is a custom plan.  What a
  generic plan would be is the generic mode's question (below).
- The plan of a statement whose binds hold ephemeral layer ids depends on
  those layers still existing (the server's garbage collector drops layers
  idle for an hour).  The tool explains them right after the request.
- Facts are per index upload and per Postgres configuration; a new upload
  or a changed `random_page_cost` needs a new `record`.

### Generic plans

```sh
python3 plans.py generic-check                # about 5 minutes, same server setup
python3 plans.py generic-record --save mylabel
```

The same anchors, the same statements and bind sets as `check`, each in
three read-only sessions: `PREPARE`, three `EXPLAIN (ANALYZE, BUFFERS)
EXECUTE` under the default (what `check` explains), then `SET LOCAL
plan_cache_mode = force_custom_plan` and three more (the control: the two
plans' facts must agree); the same under `force_generic_plan`; and `auto` with the statement executed 7 times (its
rows discarded), then `generic_plans` / `custom_plans` read from
`pg_prepared_statements`: whether Postgres, left to choose, would switch
this statement to its generic plan.  Per (anchor, shape)
`plans.generic.expected.json` holds the generic plan's facts, which facts
differ from the custom plan's (`differs`, `error` when the generic plan ran
into the 30 s timeout) and `auto_switches`.  `generic-check` fails when one
of them changes, on a new or gone shape, and on a control mismatch; a
custom plan that moved from `plans.expected.json` is printed as DRIFT and
left to `check`.  The
warm and planning times of both plans are printed, never compared (a
generic plan more than 1.5 times and 5 ms slower is marked `SLOWER`).

`generic-check` prints whether the statistics changed but, unlike `check`,
does not tell drift from a regression: after a restart of the server every
difference it prints may be drift.  Seen on 2026-12-01: the expectations
recorded and checked clean on one start, the same SQL on the next start
gave 23 differences (generic drivers, `differs`, `auto_switches`, one
fetch-more shape not sent) where `check` gave 21 facts of drift and no
regression.  Record and check both modes on one start of the server.

What the server really does with a statement (diesel-async 0.9.2, checked
on the fixtures through `pg_prepared_statements` on 2026-11-29):

- A statement diesel calls safe to cache is prepared once per pooled
  connection and kept: the query builder's statements, including those
  with the engine's own `OwnedSql` fragments and `relation::With` steps.
  These are the only ones a generic plan can reach: the own reads, the
  instance-id reads, the project and root-layer reads, and the
  edges-between read (`find_edges_between`, "candidates read" with a
  `targets` step).
- A statement built with `diesel::sql_query` or holding a
  `diesel::dsl::sql` fragment is not cached: it is prepared, executed once
  and closed, and a statement executed once is always planned with its
  values, whatever `plan_cache_mode` says.  These are most of the reads:
  parents, containers, contained, children (`referenced`), the
  containment candidates, asks, fetch more.
- The server's two pools set `plan_cache_mode = force_custom_plan` when
  they open a session (`POOL_PLAN_CACHE_MODE`, `setup_pool_session` in
  `index/src/db_diesel/index_impl.rs`), so the cached ones are planned with
  their values too.  The generic mode shows that this is still needed: on
  the 2026-11-29 upload the generic plan of the edges-between read takes
  680-890 ms where its custom plan takes 22-49 ms (`children-fs.h`,
  `children-mm`, `children-vfs_read-2`, `parents-func-mutex_lock`), and
  under `auto` Postgres switches to it after the fifth execution.  (On
  four other anchors the generic plan is the faster one, 3 ms against
  118 ms on `ask-amdgpu-kfree`: a custom plan that is not the best one,
  seen here, not fixed.)

### Safety

`EXPLAIN ANALYZE` executes its statement, and the statements come from the
server's log, which a client can write to.  So the tools trust the log as
little as they can and run psql with as little power as they can:

- **What is a trace line** (`askl_perf.py`, `trace_record`): a line that
  starts with `ASKL_SQL_TRACE ` (the trace module writes straight to
  standard error, so its lines have no logger prefix) and whose JSON has
  exactly the keys and value types `sql_trace_log.rs` writes (a statement
  line of a server from before the times may lack `time_us`); a statement
  line counts only as the next `seq` of the request line before it.  The tag
  anywhere else in a line (inside another module's message) is ignored.
- **What is explained** (`plans.py`, `refuse_reason`): a statement whose
  trace path is a read and whose text is one `SELECT` or `WITH ... SELECT`.
  Outside quoted literals and names the text holds no backslash (a psql
  meta-command), comment (`--`, `/*`), dollar quote, semicolon, colon other
  than `::` (a psql variable), prefixed literal (`E'...'`, `U&'...'`), writing
  keyword, function with side effects (`pg_terminate_backend`,
  `pg_cancel_backend`, `pg_reload_conf`, `lo_*`, `dblink*`, `set_config`,
  `nextval`, `setval`, `pg_advisory*`, `pg_sleep`, `pg_read_*`, `pg_ls_*`,
  `copy`, the `*_to_xml` functions that run a query given as text, ...),
  or row lock (`FOR UPDATE`, `FOR SHARE`, ...).  Every bind value is exactly
  one literal of its type's grammar, as the trace renders it: integers and
  integer arrays digits and a sign, text one single-quoted literal with
  doubled quotes, bytea `'\x<hex>'`, floats, booleans, `NULL`; any other
  type is refused.  Such a value cannot end the `CAST(<value> AS <type>)` it
  is pasted into.  (Passing the values as psql variables instead would still
  need the rendered literals parsed back into raw values, the same grammar
  with one more step; the grammar alone is the smaller thing to get right.)
- **How psql runs** (`askl_perf.py`, `psql_session`): through `docker compose
  exec -T db psql` (no other service is touched, nothing is recreated), one
  session per call, `BEGIN READ ONLY` ... `ROLLBACK` with `statement_timeout`
  30 s and `standard_conforming_strings` on, with `ON_ERROR_STOP`, so the
  first error ends psql, the session and the transaction.  The `PREPARE`,
  `SET LOCAL plan_cache_mode`, `EXECUTE` around a statement are written by
  the tool; only the gated statement's text and bind values come from the
  log.
- **As whom**: `--db-user` / `ASKL_PERF_DB_USER`, default `postgres`, a
  superuser, for which the tools print a warning.  **Run them as a role that
  cannot write.**  Created once by whoever owns the database (the tools never
  create roles):

  ```sql
  CREATE ROLE askl_perf_reader LOGIN;
  GRANT pg_read_all_data TO askl_perf_reader;  -- SELECT on every table (and pg_stats rows)
  ALTER ROLE askl_perf_reader SET default_transaction_read_only = on;
  ```

  ```sh
  export ASKL_PERF_DB_USER=askl_perf_reader
  ```

  `pg_read_all_data` reads every table and nothing else; with
  `default_transaction_read_only` a statement that slipped through the gate
  still cannot write, and the role holds none of the superuser functions.
  psql connects inside the `db` container, where the image's `pg_hba.conf`
  decides whether the role needs a password.

## The SQL trace log

`askld serve --sql-trace-log`, or `ASKL_SQL_TRACE_LOG=1` (documented with
the server's other variables in `askld/src/bin/askld/args.rs`).  Off by
default.  With it on, each `/query` and "load more" request is written to
standard error after it is answered, as one block of lines, each
`ASKL_SQL_TRACE ` and one JSON object: first the request (`request` number,
`endpoint`, `text`, `elapsed_ms`: the request's wall time, `statements`),
then one line per statement (`seq`, `path`, `branch`, `outcome`, `sent`,
`limit`, `ordered`, `rows`, `cut`, `time_us`, `sql`, `binds` with `type` and
`value`).  `time_us` is how long the engine waited for the statement, in
microseconds (null for one whose future never finished); the statements of
a request overlap, so their sum is not `elapsed_ms`.  `limit` is set on a read that
can be cut (the `LIMIT` its site applied and compares its rows with),
`ordered` says whether the select that `LIMIT` closes has an `ORDER BY`,
`rows` is what it returned, and `cut` is `"ordered"` or `"unordered"` when it returned as many
rows as its limit: `"unordered"` means its select has no `ORDER BY`, so the
rows it kept are whichever the plan reached first.  The format is described in
`askld/src/bin/askld/sql_trace_log.rs`.  **The bind values are the
requests' data** (names, ids, paths): use it only where the log may hold
the queries.

### Lines the log did not keep

The trace goes from standard error through docker's log driver to
`docker compose logs`.  On the dev host the daemon's default driver is
`journald`, which rate-limits: `RateLimitBurst=10000` messages per 30 s for
all of `docker.service`, and past it whole lines are dropped, with only a
`Suppressed N messages from docker.service` in `journalctl` to say so.
Reproduced on 2026-12-01 with main's image under the trace overlay as it
was: 219 unpaced `/query` requests (`hot` and `set40`, three times each,
46 s) wrote 158 blocks (21,101 lines) to the log, the last 61 requests
none at all, and journald suppressed 6,273 messages.  The tools did not
notice: every block left was whole and the request numbers had no gap,
because the loss was at the end.

So:

- **The trace overlays choose the `local` log driver** for `askld`
  (`compose.sql-trace.yaml`, `compose.cache-classes.yaml`): files of the
  daemon's own, no rate limit, `docker compose logs` works as before, and
  bounded: 5 files of 100 MB, rotated, older ones compressed.  The same 219
  requests under it: 219 blocks, 24,779 lines, nothing lost.  The plain
  configuration (`compose.yaml` + `compose.dev.yaml`) keeps the daemon's
  default.
- **The server names each traced request's block** in its response
  (header `x-askl-trace-request: <request>`), and `plans.py` asks the log
  for exactly that block: missing, or with fewer statement lines than its
  head line says, is an error that names the request and the log driver,
  never a quietly older block (the second run's, which is also in the
  window).
- **Every reader checks the stretch of log it reads** (`trace_scan` in
  `askl_perf.py`): a block with fewer statement lines than its head says,
  statement lines without their head, a request number missing between two
  that are there (requests are numbered from the server's start and every
  one is logged), or a line that starts with the tag and does not parse is
  a loss.  `cache_classes.py` and `plans.py` against a server without the
  header fail on any loss; with the header `plans.py` fails when its own
  block is not whole and warns about losses elsewhere.  A whole block lost
  after the last block of the stretch shows only through the header.

## Cache classes under an ephemeral chain

```sh
cd ../../compose                              # from askl/perf
docker compose -f compose.yaml -f compose.dev.yaml \
  -f ../askl/perf/compose.cache-classes.yaml \
  up -d --no-deps askld                       # trace on, result cache at its default
cd ../askl/perf
python3 cache_classes.py run mylabel          # about 3 minutes on dev
python3 cache_classes.py report mylabel       # the tables again, from the files
python3 cache_classes.py answers mylabel      # compare plain and chained answers again
```

In one server session it sends the hot batch twice as it is, then twice
with each query under an ephemeral chain, `search("zqxjvkwq") where project("<p>")`
on a line before the query (a search that matches nothing in the index: no
row is added to the answer, but its layer is materialised and becomes the
chain of the statement after it), then the chain giver alone.  It counts,
from the trace log, per pass and per cache key class (`plain`, `combined`,
`persistent`, `ephemeral`, and the uncached paths) the statements, hits and
misses, and lists the read shapes of the chained pass that share no cache key
with the plain passes.  The overlay sets `ASKL_SQL_CACHE_BYTES` back to the
server's default (dev runs with 0); the run refuses a server whose cache does
not answer a repeated request.  Ephemeral layers it materialises are written
by the server, as for any query with a `search`.

## The older files here

`run.py`, `queries.txt`, `poison_check.py`, `probe_baseline.sql`,
`BUDGET_GATE.md`, `PROBE_BASELINE.md` are earlier, separate tools (cold
latency harness, budget notes) and are not part of these checks.
