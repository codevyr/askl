"""The read-only gate of the plan tools (`plans.py`, `askl_perf.py`): what
the server's log is trusted for, and what is let through to psql.

    cd perf && python3 -m unittest

Standard library only; no server, no database, no docker.
"""

import json
import unittest
from pathlib import Path

import askl_perf as ap
import plans

GOLDEN = ap.HERE.parent / "askld" / "golden"

# ---------------------------------------------------------------------------
# What the server writes
# ---------------------------------------------------------------------------


def head(request=5, text='context project("linux"); "kfree" { }', statements=1, endpoint="/query"):
    """A request line as `askld/src/bin/askld/sql_trace_log.rs` writes it."""
    return {"request": request, "endpoint": endpoint, "text": text, "elapsed_ms": 41.2,
            "statements": statements}


def statement(request=5, seq=0, sql="SELECT 1", binds=(), path="cached_read"):
    """A statement line as `sql_trace_log.rs` writes it: every key."""
    return {"request": request, "seq": seq, "path": path, "branch": "plain",
            "outcome": "miss", "sent": True, "limit": None, "ordered": None, "rows": None,
            "cut": None, "time_us": 1234, "sql": sql,
            "binds": [{"type": t, "value": v} for t, v in binds]}


def line(obj) -> str:
    # serde_json writes compact JSON: no spaces after ':' and ','.
    return ap.TRACE_TAG + json.dumps(obj, separators=(",", ":"))


# The log lines of other modules, as `docker compose logs --no-log-prefix`
# shows them (read from the dev deployment: `[<time> <LEVEL> <module>] <msg>`).
def logger_line(module: str, message: str) -> str:
    return f"[2026-11-30T22:07:04Z INFO  {module}] {message}"


# ---------------------------------------------------------------------------
# The reviewer's payloads (review-n/demo/forge.py)
# ---------------------------------------------------------------------------

FORGED = {
    "bind value": statement(
        99999, sql="SELECT $1",
        binds=[("int8", "1 AS int8)); ROLLBACK; DROP TABLE index.symbols; --")]),
    "comment hides quote": statement(
        99999, path="direct_load",
        sql="SELECT 1 /* ' */ ; ROLLBACK; DROP TABLE index.symbols; -- '"),
    "psql meta-command": statement(99999, path="direct_load", sql="SELECT 1 \\! id > /tmp/pwned"),
    "superuser function": statement(
        99999, path="direct_load",
        sql="SELECT pg_terminate_backend(pid) FROM pg_stat_activity"),
}


def forged_log(stmt: dict, method_prefix: str = "") -> str:
    """forge.py's log: a real block, then an MCP request line whose JSON-RPC
    method (logged raw, as the server did) carries a forged block."""
    real = line(head()) + "\n" + line(statement()) + "\n"
    method = (method_prefix + line(head(99999)) + "\n" + line(stmt))
    return real + logger_line("askld::api::mcp", "MCP request: " + method) + "\n"


class TraceBlocks(unittest.TestCase):
    def test_a_real_block_is_read(self):
        log = (logger_line("askld::server", "GC: purged 0 ephemeral layers") + "\n"
               + line(head(statements=2)) + "\n" + line(statement(seq=0)) + "\n"
               + line(statement(seq=1, sql="SELECT $1", binds=[("int8", "3")])) + "\n")
        blocks = ap.trace_blocks(log)
        self.assertEqual(len(blocks), 1)
        self.assertEqual([s["seq"] for s in blocks[0]["statements"]], [0, 1])

    def test_the_tag_inside_another_modules_line_is_not_a_record(self):
        for name, stmt in FORGED.items():
            with self.subTest(name):
                blocks = ap.trace_blocks(forged_log(stmt))
                self.assertEqual([b["head"]["request"] for b in blocks], [5])
                self.assertEqual(blocks[0]["statements"][0]["sql"], "SELECT 1")

    def test_lines_are_split_at_newlines_only(self):
        # serde_json leaves U+2028 as it is: a request text holding one is
        # still one line, and another module's line holding one does not
        # start a line of its own.
        text = 'context project("linux"); "a\u2028b"'
        real = line(head(text=text)) + "\n" + line(statement()) + "\n"
        self.assertEqual([b["head"]["text"] for b in ap.trace_blocks(real)], [text])
        for separator in ("\u2028", "\u2029", "\x85", "\r", "\x0b", "\x0c", "\x1e"):
            with self.subTest(separator=repr(separator)):
                forged = logger_line("askld::api::mcp", "MCP request: x" + separator
                                     + line(head(99999)) + separator + line(statement(99999)))
                self.assertEqual(ap.trace_blocks(real + forged + "\n")[-1]["head"]["request"], 5)
                self.assertEqual(len(ap.trace_blocks(real + forged + "\n")), 1)

    def test_a_record_with_other_keys_or_types_is_not_a_record(self):
        good_head, good_stmt = head(), statement()
        bad_heads = [
            {**good_head, "extra": 1},
            {k: v for k, v in good_head.items() if k != "elapsed_ms"},
            {**good_head, "statements": "1"},
            {**good_head, "statements": True},
            {**good_head, "text": 7},
        ]
        bad_stmts = [
            {**good_stmt, "extra": 1},
            {k: v for k, v in good_stmt.items() if k != "cut"},
            {**good_stmt, "sql": ["SELECT 1"]},
            {**good_stmt, "seq": 1},  # not the next statement of its block
            {**good_stmt, "request": 6},
            {**good_stmt, "binds": [{"type": "int8", "value": 1}]},
            {**good_stmt, "binds": [{"type": "int8", "value": "1", "x": "y"}]},
            {**good_stmt, "binds": {"type": "int8", "value": "1"}},
            {**good_stmt, "sent": "true"},
            {**good_stmt, "path": "elsewhere"},
        ]
        for bad in bad_heads:
            with self.subTest(head=bad):
                self.assertEqual(ap.trace_blocks(line(bad) + "\n" + line(good_stmt)), [])
        for bad in bad_stmts:
            with self.subTest(statement=bad):
                self.assertEqual(ap.trace_blocks(line(good_head) + "\n" + line(bad)), [])
        self.assertEqual(ap.trace_blocks(line(good_head) + "\n{not json"), [])
        self.assertEqual(ap.trace_blocks(ap.TRACE_TAG + "{not json\n"), [])


# ---------------------------------------------------------------------------
# The gate
# ---------------------------------------------------------------------------


def stmt_with(sql: str, binds=(), path="direct_load") -> dict:
    return statement(sql=sql, binds=binds, path=path)


REFUSED_SQL = {
    "a semicolon": "SELECT 1; SELECT 2",
    "a line comment": "SELECT 1 -- x",
    "a block comment": "SELECT 1 /* x */",
    "a comment hiding a quote": "SELECT 1 /* ' */ ; ROLLBACK; -- '",
    "a backslash": "SELECT 1 \\! id",
    "a psql meta-command after a literal": "SELECT 'a' \\g /tmp/x",
    "a dollar quote": "SELECT $$x$$",
    "a tagged dollar quote": "SELECT $q$x$q$",
    "an escape string": "SELECT E'\\x27'",
    "a lower-case escape string": "SELECT e'a'",
    "a unicode string": "SELECT U&'d\\0061t'",
    "a unicode identifier": 'SELECT U&"d\\0061t" FROM t',
    "a psql variable": "SELECT :foo",
    "a quoted psql variable": "SELECT :'foo'",
    "an unterminated literal": "SELECT 'a",
    "an unterminated identifier": 'SELECT "a',
    "pg_terminate_backend": "SELECT pg_terminate_backend(pid) FROM pg_stat_activity",
    "pg_cancel_backend": "SELECT pg_cancel_backend(1)",
    "pg_reload_conf": "SELECT pg_reload_conf()",
    "lo_export": "SELECT lo_export(1, '/tmp/x')",
    "lo_import": "SELECT lo_import('/etc/passwd')",
    "lowrite": "SELECT lowrite(0, 'x')",
    "dblink": "SELECT * FROM dblink('host=x', 'DROP TABLE t') AS t(a int)",
    "dblink_exec": "SELECT dblink_exec('DROP TABLE t')",
    "set_config": "SELECT set_config('default_transaction_read_only', 'off', false)",
    "nextval": "SELECT nextval('index.symbols_id_seq')",
    "setval": "SELECT setval('index.symbols_id_seq', 1)",
    "pg_advisory_lock": "SELECT pg_advisory_lock(1)",
    "pg_advisory_xact_lock_shared": "SELECT pg_advisory_xact_lock_shared(1)",
    "pg_sleep": "SELECT pg_sleep(100)",
    "pg_read_file": "SELECT pg_read_file('/etc/passwd')",
    "pg_read_binary_file": "SELECT pg_read_binary_file('/etc/passwd')",
    "pg_ls_dir": "SELECT pg_ls_dir('.')",
    "a quoted function name": 'SELECT "pg_sleep"(100)',
    "a qualified function name": "SELECT pg_catalog.pg_sleep(100)",
    "an upper-case function name": "SELECT PG_SLEEP(100)",
    "copy": "WITH x AS (SELECT 1) COPY x TO '/tmp/x'",
    "query_to_xml": "SELECT query_to_xml('DELETE FROM t RETURNING 1', true, false, '')",
    "FOR UPDATE": "SELECT id FROM index.symbols FOR UPDATE",
    "FOR SHARE": "SELECT id FROM index.symbols FOR SHARE",
    "FOR NO KEY UPDATE": "SELECT id FROM index.symbols FOR NO KEY UPDATE",
    "FOR KEY SHARE": "SELECT id FROM index.symbols FOR KEY SHARE",
    "a writing keyword": "WITH d AS (DELETE FROM t RETURNING 1) SELECT 1",
    "not a SELECT": "DELETE FROM t",
}

REFUSED_BINDS = {
    "an int with SQL after it": ("int8", "1 AS int8)); ROLLBACK; DROP TABLE index.symbols; --"),
    "an int with a space": ("int8", "1 2"),
    "an int with a letter": ("int4", "1e3"),
    "an empty int": ("int8", ""),
    "a bare sign": ("int8", "-"),
    "a unicode digit": ("int8", "١"),
    "text with SQL after it": ("text", "'a' AS text)); DROP TABLE t; --'"),
    "text with an undoubled quote": ("text", "'it's'"),
    "text with something after it": ("text", "'a' || 'b'"),
    "text not quoted": ("text", "a"),
    "text opened only": ("text", "'a"),
    "text with a NUL": ("text", "'a\x00'"),
    "an escape string": ("text", "E'a'"),
    "an int array with SQL inside": ("int8[]", "ARRAY[1]); DROP TABLE t; --"),
    "an int array with an expression": ("int8[]", "ARRAY[1+1]"),
    "an int array not closed": ("int8[]", "ARRAY[1"),
    "an int array with text": ("int8[]", "ARRAY['1']"),
    "a text array with SQL after it": ("text[]", "ARRAY['a'] || ARRAY['b']"),
    "a text array with an undoubled quote": ("text[]", "ARRAY['it's']"),
    "a float with a letter": ("float8", "1.0e5x"),
    "a float as an identifier": ("float8", "NaN"),
    "a boolean expression": ("bool", "true OR false"),
    "bytea not hex": ("bytea", "'\\xzz'"),
    "bytea with something after it": ("bytea", "'\\x00' || 'a'"),
    "a type with a value the trace cannot render": ("int8", "<bytes:00>"),
    "a type it has no name for": ("oid:12345", "1"),
    "an odd type": ("int8) AS SELECT 1; --", "1"),
    "a type outside the engine's binds": ("timestamptz", "'2026-01-01'"),
    "a NULL with a tail": ("int8", "NULL; DROP TABLE t"),
}


class Gate(unittest.TestCase):
    def test_every_forged_statement_is_refused(self):
        for name, stmt in FORGED.items():
            with self.subTest(name):
                self.assertIsNotNone(plans.refuse_reason(stmt))
                with self.assertRaises(RuntimeError):
                    plans.prepared(stmt, "n5_read")

    def test_refused_sql(self):
        for name, sql in REFUSED_SQL.items():
            with self.subTest(name, sql=sql):
                self.assertIsNotNone(plans.refuse_reason(stmt_with(sql)))

    def test_refused_bind_values(self):
        for name, (sql_type, value) in REFUSED_BINDS.items():
            with self.subTest(name, value=value):
                self.assertIsNotNone(
                    plans.refuse_reason(stmt_with("SELECT $1", [(sql_type, value)])))

    def test_quotes_inside_literals_and_identifiers_are_text(self):
        # Doubled quotes and the other kind of quote inside a quoted run are
        # text, not ends; what follows the run is still checked.
        accepted = [
            "SELECT 'it''s; -- /* \\ $$ :x'",
            'SELECT "a""b; --" FROM t',
            "SELECT '\"' FROM t",
            "SELECT \"'\" FROM t",
            "SELECT x::text FROM t",
            "SELECT 'a' AS \"FOR UPDATE\"",
        ]
        for sql in accepted:
            with self.subTest(sql=sql):
                self.assertIsNone(plans.refuse_reason(stmt_with(sql)))
        refused = [
            "SELECT 'it''s' ; SELECT 1",
            'SELECT "a""b" -- x',
            "SELECT '''' /* x */",
        ]
        for sql in refused:
            with self.subTest(sql=sql):
                self.assertIsNotNone(plans.refuse_reason(stmt_with(sql)))


# ---------------------------------------------------------------------------
# What the engine really sends: every statement of the golden files
# ---------------------------------------------------------------------------

# Representative values per type, as the trace renders them
# (`index/src/db_diesel/sql_trace.rs`, `literal`).
VALUES = {
    "int2": ["0", "-7", "32767", "NULL"],
    "int4": ["0", "1", "-2147483648", "NULL"],
    "int8": ["6", "1001", "-5", "9223372036854775807", "NULL"],
    "float4": ["0", "1.5", "-0.25", "NULL"],
    "float8": ["1", "0.000001", "-3.5", "NULL"],
    "bool": ["true", "false", "NULL"],
    "text": ["'test_project'", "''", "'it''s'", "'%\\_c'", "'data\\_%'", "'a; b -- c /* $$'",
             "'line\nbreak'", "NULL"],
    "varchar": ["'v'", "'it''s'"],
    "bytea": ["'\\xbeef'", "'\\x'", "NULL"],
    "int2[]": ["ARRAY[1,-2]"],
    "int4[]": ["ARRAY[1]", "ARRAY[1,8,6]", "ARRAY[]", "ARRAY[3,NULL]"],
    "int8[]": ["ARRAY[1000001]", "ARRAY[]", "ARRAY[230,240,250,260,270]", "ARRAY[3,-5,3]",
               "ARRAY[1,NULL]", "NULL"],
    "text[]": ["ARRAY['a','it''s','x,y']", "ARRAY[]", "ARRAY[NULL,'b']"],
    "bool[]": ["ARRAY[true,false]"],
    "float8[]": ["ARRAY[1.5,-2]"],
}


def golden_statements():
    """{hash: (sql, [bind types], path)} of every statement a golden file
    cites with its binds, from `sql.dict` and the `sql:` sections."""
    texts, key, body = {}, None, []
    for raw in (GOLDEN / "sql.dict").read_text().split("\n"):
        if raw.startswith("## "):
            if key:
                texts[key] = "\n".join(body).rstrip("\n")
            key, body = raw[3:].strip(), []
        elif key:
            body.append(raw)
    if key:
        texts[key] = "\n".join(body).rstrip("\n")
    cited = {}
    for path in sorted(GOLDEN.rglob("*.golden")):
        lines = path.read_text().split("\n")
        for i, raw in enumerate(lines[:-1]):
            words = raw.split()
            if not (raw.startswith("    ") and words and words[0][:-1].isdigit()
                    and words[0].endswith("x")):
                continue
            hashes = [w[1:] for w in words if w.startswith("#") and len(w) == 17]
            following = lines[i + 1].strip()
            if not hashes or not following.startswith("binds:"):
                continue
            types = [t for t, _ in bind_pairs(following[len("binds:"):].strip())]
            route = "direct_load" if words[1] == "DirectLoad" else "cached_read"
            cited.setdefault(hashes[0], (texts[hashes[0]], types, route))
    return texts, cited


def bind_pairs(text: str) -> list:
    """The (type, value) pairs of a golden `binds:` line (`int8 6; text
    'a; b'`): a scanner, since a text value can hold '; '."""
    pairs, i = [], 0
    while i < len(text):
        space = text.index(" ", i)
        sql_type, start = text[i:space], space + 1
        i, in_quote = start, False
        while i < len(text) and (in_quote or not text.startswith("; ", i)):
            if text[i] == "'":
                in_quote = not in_quote
            i += 1
        pairs.append((sql_type, text[start:i]))
        i += 2
    return pairs


class GoldenStatements(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.texts, cls.cited = golden_statements()

    def test_the_golden_files_were_read(self):
        self.assertGreater(len(self.texts), 700)
        self.assertGreater(len(self.cited), 700)
        types = {t for _, ts, _ in self.cited.values() for t in ts}
        self.assertEqual(types, {"int4", "int4[]", "int8", "int8[]", "text"})

    def test_every_golden_read_is_accepted_with_values_of_its_types(self):
        variants = max(len(v) for v in VALUES.values())
        for key, (sql, types, route) in sorted(self.cited.items()):
            for k in range(variants):
                binds = [(t, VALUES[t][k % len(VALUES[t])]) for t in types]
                stmt = statement(sql=sql, binds=binds, path=route)
                with self.subTest(key, variant=k):
                    self.assertIsNone(plans.refuse_reason(stmt))
                    prepare, execute = plans.prepared(stmt, "n5_read")
                    self.assertIn(sql, prepare)
                    for t, v in binds:
                        self.assertIn(f"CAST({v} AS {t})", execute)

    def test_every_golden_text_is_accepted(self):
        # The SQL texts cited only elsewhere too (as reads with no binds).
        for key, sql in sorted(self.texts.items()):
            if key in self.cited:
                continue
            with self.subTest(key):
                self.assertIsNone(plans.sql_refusal(sql), sql[:200])

    def test_every_type_of_the_trace_is_accepted_with_its_values(self):
        for sql_type, values in VALUES.items():
            for value in values:
                with self.subTest(sql_type, value=value):
                    self.assertIsNone(
                        plans.refuse_reason(stmt_with("SELECT $1", [(sql_type, value)])))

    def test_every_golden_text_bind_value_is_accepted(self):
        seen = set()
        for path in GOLDEN.rglob("*.golden"):
            for raw in path.read_text().split("\n"):
                raw = raw.strip()
                if raw.startswith("binds:"):
                    seen.update(v for t, v in bind_pairs(raw[len("binds:"):].strip())
                                if t == "text")
        self.assertGreater(len(seen), 50)
        for value in sorted(seen):
            with self.subTest(value=value):
                self.assertIsNone(plans.refuse_reason(stmt_with("SELECT $1", [("text", value)])))


# ---------------------------------------------------------------------------
# The psql session
# ---------------------------------------------------------------------------


class PsqlSession(unittest.TestCase):
    def setUp(self):
        self.calls = []
        self.saved = (ap.compose, ap.DB_USER)

        def compose(compose_dir, *args, stdin=None, timeout=0):
            self.calls.append((args, stdin.decode() if stdin else None))
            return b""
        ap.compose = compose

    def tearDown(self):
        ap.compose, ap.DB_USER = self.saved

    def test_the_session_is_read_only_stops_at_an_error_and_runs_as_the_db_user(self):
        ap.set_db_user("askl_reader")
        ap.psql_session(".", "SELECT 1;")
        args, script = self.calls[0]
        self.assertIn("ON_ERROR_STOP=1", args)
        self.assertEqual(args[args.index("-U") + 1], "askl_reader")
        lines = script.splitlines()
        self.assertEqual(lines[1], "BEGIN READ ONLY;")
        self.assertIn("SET LOCAL standard_conforming_strings = on;", lines)
        self.assertTrue(any(l.startswith("SET LOCAL statement_timeout") for l in lines))
        self.assertEqual(lines[-1], "ROLLBACK;")

    def test_the_default_user_is_unchanged_and_warned_about(self):
        import contextlib
        import io
        ap.set_db_user(ap.DEFAULT_DB_USER)
        self.assertEqual(ap.DEFAULT_DB_USER, "postgres")
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            ap.psql_session(".", "SELECT 1;")
        self.assertIn("WARNING", err.getvalue())
        self.assertIn("ASKL_PERF_DB_USER", err.getvalue())

    def test_an_odd_db_user_is_refused(self):
        with self.assertRaises(ValueError):
            ap.set_db_user("x -c DROP")


if __name__ == "__main__":
    unittest.main()
