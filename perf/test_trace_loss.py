"""Lines of the server's SQL trace that never reached the log (a log driver
that drops, as journald does when it rate-limits): the tools must say so,
never read what is left as if it were the whole trace.

    cd perf && python3 -m unittest

Standard library only; stubs for the log and the server.
"""

import types
import unittest

import askl_perf as ap
import plans
from test_plans_gate import head, line, logger_line, statement

TEXT = 'context project("linux"); "kfree" { }'


def block(request, statements=2, text=TEXT, keep=None, endpoint="/query"):
    """The log lines of one request: its head, then its statements; `keep`
    the indexes (0 = head) of the lines that reached the log."""
    lines = [line(head(request, text=text, statements=statements, endpoint=endpoint))]
    lines += [line(statement(request, seq=s, sql=f"SELECT {s}")) for s in range(statements)]
    keep = range(len(lines)) if keep is None else keep
    return "".join(lines[i] + "\n" for i in keep)


class TraceScan(unittest.TestCase):
    def test_a_whole_log_has_no_loss(self):
        log = block(5) + logger_line("askld::server", "GC") + "\n" + block(6)
        blocks, losses = ap.trace_scan(log)
        self.assertEqual([b["head"]["request"] for b in blocks], [5, 6])
        self.assertEqual(losses, [])

    def test_a_statement_line_lost(self):
        blocks, losses = ap.trace_scan(block(5, statements=3, keep=[0, 1, 3]) + block(6))
        self.assertEqual([b["head"]["request"] for b in blocks], [6])
        self.assertEqual(len(losses), 1, losses)
        self.assertIn("request 5", losses[0])
        self.assertIn("1 of 3", losses[0])

    def test_a_head_line_lost(self):
        _, losses = ap.trace_scan(block(5) + block(6, keep=[1, 2]) + block(7))
        self.assertTrue(any("request 6" in l for l in losses), losses)

    def test_a_whole_block_lost_shows_as_a_gap_in_the_request_numbers(self):
        _, losses = ap.trace_scan(block(5) + block(8))
        self.assertTrue(any("6" in l and "7" in l for l in losses), losses)

    def test_a_damaged_trace_line(self):
        log = block(5) + ap.TRACE_TAG + '{"request":6,"endpoint":"/qu\n' + block(7)
        _, losses = ap.trace_scan(log)
        self.assertTrue(any("damaged" in l for l in losses), losses)

    def test_the_window_may_open_inside_a_block(self):
        # `--since` can cut the first block: its head before the window.
        _, losses = ap.trace_scan(block(4, keep=[2]) + block(5))
        self.assertEqual(losses, [])


class TracedRequest(unittest.TestCase):
    def setUp(self):
        self.saved = ap.server_log_since
        self.log = ""
        ap.server_log_since = lambda compose_dir, since: self.log

    def tearDown(self):
        ap.server_log_since = self.saved

    def traced(self, request=None):
        return ap.traced_request(".", "2026-12-01T00:00:00Z", "/query", TEXT, wait_s=0,
                                 request=request)

    def test_the_numbered_block_is_returned(self):
        self.log = block(5) + block(6)
        self.assertEqual(self.traced(request=5)["head"]["request"], 5)

    def test_the_numbered_block_incomplete_fails_loudly(self):
        self.log = block(5) + block(6, keep=[0, 2])
        with self.assertRaisesRegex(RuntimeError, "request 6.*incomplete|incomplete.*request 6"):
            self.traced(request=6)

    def test_the_numbered_block_gone_is_not_replaced_by_an_earlier_one(self):
        # The second run's block is in the window; the third's was dropped.
        self.log = block(5)
        with self.assertRaisesRegex(RuntimeError, "request 6"):
            self.traced(request=6)

    def test_without_a_number_a_loss_in_the_window_fails_loudly(self):
        self.log = block(5) + block(7)
        with self.assertRaisesRegex(RuntimeError, "lost|incomplete"):
            self.traced()

    def test_without_a_number_a_whole_log_still_works(self):
        self.log = block(5) + block(6)
        self.assertEqual(self.traced()["head"]["request"], 6)


class PlansAsksForItsOwnRequest(unittest.TestCase):
    """`plans.py` takes the request number the server sends back with the
    third run (`x-askl-trace-request`) and asks the log for that block."""

    def setUp(self):
        self.saved = (ap.http_headers, ap.traced_request)
        self.asked = []
        number = iter(range(40, 50))

        def http_headers(server, method, path, body=None):
            return 200, b'{"nodes":[]}', 0.1, {ap.TRACE_REQUEST_HEADER: str(next(number))}

        def traced_request(compose_dir, since, endpoint, text, wait_s=10.0, request=None):
            self.asked.append(request)
            return {"head": {"request": request}, "statements": []}

        ap.http_headers, ap.traced_request = http_headers, traced_request

    def tearDown(self):
        ap.http_headers, ap.traced_request = self.saved

    def test_the_third_runs_number_is_asked_for(self):
        args = types.SimpleNamespace(project="linux", server="http://x", compose_dir=".")
        plans.traced_statements(args, {"name": "a", "kind": "query", "query": '"kfree"'})
        self.assertEqual(self.asked, [42])


if __name__ == "__main__":
    unittest.main()
