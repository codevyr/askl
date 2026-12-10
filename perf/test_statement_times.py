"""How long each statement took (`time_us` in the server's trace log) and the
tool that lists a query's statements by time (`timings.py`).

    cd perf && python3 -m unittest

Standard library only; a fixed log text and stubs for the server.
"""

import io
import types
import unittest
from contextlib import redirect_stdout

import askl_perf as ap
import timings
from test_plans_gate import head, line, logger_line, statement

TEXT = 'context project("linux"); macro { "task_struct" }'

# Three statements of one request as the server logs them: a parents read
# (cut), a probe, a cache hit; and another request's block.
PARENTS = ('SELECT "index"."symbol_refs"."id" FROM "index"."symbol_refs" INNER JOIN '
           '"index"."symbol_instances" AS "parent_decls" ON true LIMIT $1')
PROBE = 'SELECT "index"."symbol_instances"."id" FROM "index"."symbol_instances" LIMIT $1'
OWN = 'SELECT "index"."symbols"."id" FROM "index"."symbols" LIMIT $1'


def timed(request, seq, sql, time_us, rows=None, limit=None, cut=None, outcome="miss",
          branch="plain", path="cached_read"):
    return {**statement(request, seq=seq, sql=sql, path=path), "time_us": time_us,
            "rows": rows, "limit": limit, "cut": cut, "outcome": outcome,
            "branch": branch, "sent": outcome != "hit",
            "ordered": None if limit is None else False}


LOG = "\n".join([
    logger_line("askld::server", "listening"),
    line({**head(41, text=TEXT, statements=3), "elapsed_ms": 880.4}),
    line(timed(41, 0, OWN, 412, rows=1, limit=1001, outcome="hit", branch="persistent")),
    line(timed(41, 1, PARENTS, 291_402, rows=1001, limit=1001, cut="unordered")),
    line(timed(41, 2, PROBE, 288_007, rows=3, limit=6, path="direct_load", branch=None,
               outcome=None)),
    line({**head(42, text="other", statements=1)}),
    line(timed(42, 0, OWN, 5)),
]) + "\n"


class TheLogSaysHowLongAStatementTook(unittest.TestCase):
    def test_a_statement_line_with_its_time_is_read(self):
        blocks, losses = ap.trace_scan(LOG)
        self.assertEqual(losses, [])
        self.assertEqual([s["time_us"] for s in blocks[0]["statements"]], [412, 291_402, 288_007])

    def test_a_statement_never_finished_has_no_time(self):
        log = line(head(5)) + "\n" + line(timed(5, 0, OWN, None)) + "\n"
        self.assertEqual(ap.trace_blocks(log)[0]["statements"][0]["time_us"], None)

    def test_a_line_of_a_server_before_the_times_is_still_read(self):
        old = {k: v for k, v in statement(5).items() if k != "time_us"}
        self.assertEqual(len(ap.trace_blocks(line(head(5)) + "\n" + line(old) + "\n")), 1)

    def test_a_time_that_is_not_an_integer_is_not_a_record(self):
        for bad in ("12", 1.5, True):
            with self.subTest(bad=bad):
                log = line(head(5)) + "\n" + line({**statement(5), "time_us": bad}) + "\n"
                self.assertEqual(ap.trace_blocks(log), [])


class StatementsByTime(unittest.TestCase):
    def block(self):
        return ap.trace_blocks(LOG)[0]

    def test_the_statements_come_slowest_first(self):
        rows = timings.by_time(self.block())
        self.assertEqual([r["seq"] for r in rows], [1, 2, 0])
        self.assertEqual(rows[0]["label"], "parents read")
        self.assertEqual(rows[1]["label"], "instance ids")
        self.assertEqual(rows[0]["shape"], ap.sha16(PARENTS))

    def test_the_report_prints_time_rows_cut_cache_shape_and_label(self):
        text = timings.report(self.block())
        lines = text.splitlines()
        self.assertIn("880.4 ms wall", lines[0])
        self.assertIn("3 statements", lines[0])
        self.assertIn("579.821 ms summed", lines[0])
        body = [l for l in lines if ap.sha16(PARENTS) in l or ap.sha16(PROBE) in l
                or ap.sha16(OWN) in l]
        self.assertEqual(len(body), 3)
        self.assertTrue(body[0].lstrip().startswith("291.402"), body[0])
        for want in ("1001", "unordered", "plain miss", ap.sha16(PARENTS), "parents read"):
            self.assertIn(want, body[0])
        self.assertIn("direct_load", body[1])
        self.assertIn("persistent hit", body[2])
        self.assertTrue(body[2].lstrip().startswith("0.412"), body[2])

    def test_top_keeps_the_slowest(self):
        text = timings.report(self.block(), top=1)
        self.assertIn(ap.sha16(PARENTS), text)
        self.assertNotIn(ap.sha16(PROBE), text)
        self.assertIn("2 more", text)

    def test_a_statement_without_a_time_comes_last(self):
        log = (line(head(5, statements=2)) + "\n" + line(timed(5, 0, OWN, None)) + "\n"
               + line(timed(5, 1, PROBE, 3)) + "\n")
        rows = timings.by_time(ap.trace_blocks(log)[0])
        self.assertEqual([r["time_us"] for r in rows], [3, None])
        self.assertIn("?", timings.report(ap.trace_blocks(log)[0]))


class TheToolSendsTheQueryWarm(unittest.TestCase):
    """Three runs, the third's block by the number the server sent back."""

    def setUp(self):
        self.saved = (ap.http_headers, ap.traced_request)
        self.sent, self.asked = [], []
        number = iter(range(39, 50))

        def http_headers(server, method, path, body=None):
            self.sent.append(body.decode())
            return 200, b'{"nodes":[]}', 0.1, {ap.TRACE_REQUEST_HEADER: str(next(number))}

        def traced_request(compose_dir, since, endpoint, text, wait_s=10.0, request=None):
            self.asked.append(request)
            return ap.trace_blocks(LOG)[0]

        ap.http_headers, ap.traced_request = http_headers, traced_request

    def tearDown(self):
        ap.http_headers, ap.traced_request = self.saved

    def test_one_query(self):
        args = types.SimpleNamespace(project="linux", server="http://x", compose_dir=".",
                                     top=0)
        out = io.StringIO()
        with redirect_stdout(out):
            timings.run(args, ['macro { "task_struct" }'])
        self.assertEqual(self.sent, [TEXT] * 3)
        self.assertEqual(self.asked, [41])
        self.assertIn(TEXT, out.getvalue())
        self.assertIn("parents read", out.getvalue())


if __name__ == "__main__":
    unittest.main()
