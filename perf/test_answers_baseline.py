"""`answers.py` for a baseline of another deployment: what `record` keeps
(the deployment, the pause, a failed request), and what `compare` prints
and decides (index identity, cold and warm times, failed queries, capped
answers that differ).  Stubs for the server and docker.

    cd perf && python3 -m unittest
"""

import contextlib
import io
import json
import shutil
import socket
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

import answers
import askl_perf as ap

SETTINGS = {"ASKL_SQL_CACHE_BYTES": "unset", "ASKL_QUERY_TIMEOUT": "30",
            "command_flags": ["--host"]}


def query(n, times, answer, status=200, name=None):
    return {"set": "hot", "n": n, "name": name or f"hot-{n:02d}", "query": f'"q{n}"',
            "status": status, "times_s": times, "warm_s": times[-1],
            "hashes": [answers.answer_hash(answer)] * 3, "stable": True}


def write_run(root: Path, label: str, entries, settings=SETTINGS, layer="aa",
              deployment=None):
    """entries: (times, answer, status)."""
    run_dir = root / label
    (run_dir / "answers").mkdir(parents=True)
    qs = []
    for n, (times, answer, status) in enumerate(entries):
        q = query(n, times, answers.parse_answer(status, answer) if status != 200 else answer,
                  status)
        body = answer if isinstance(answer, bytes) else json.dumps(answer).encode()
        (run_dir / "answers" / f"{q['name']}.json").write_bytes(body)
        qs.append(q)
    server = {"server": "http://x", "container_image_id": "sha256:" + label,
              "container_started": "2026-12-01T10:00:00.123456789Z", "settings": settings}
    if deployment is not None:
        server["deployment"] = deployment
    index = {"project_id": 1}
    if layer is not None:
        index["root_layer_hash"] = layer
    meta = {"label": label, "started": "2026-12-01T10:02:00.000000Z", "server": server,
            "index": index, "queries": qs}
    (run_dir / "run.json").write_text(json.dumps(meta))


EMPTY = {"nodes": [], "edges": []}


class FullQuery(unittest.TestCase):
    """What is sent: a `context` line holding the project, then the query, so
    the project holds for every statement of it at every depth, a source or
    `quiet` in front included."""

    def test_the_project_is_a_context_line_in_front(self):
        self.assertEqual(ap.full_query("linux", '"kfree" { }'),
                         'context project("linux"); "kfree" { }')

    def test_a_query_that_begins_with_a_source_or_quiet_is_sent_whole(self):
        for query in ['search("abc")', 'quiet @x "a"; #x { }', '@x "a"; #x where func']:
            self.assertEqual(ap.full_query("p", query), f'context project("p"); {query}')


class Compare(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def compare(self, a, b, **flags):
        args = dict(runs_dir=str(self.tmp), a=a, b=b, verbose=False, ignore_settings=False,
                    ignore_index=False, cold_threshold=5.0, respelled=None)
        args.update(flags)
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = answers.cmd_compare(types.SimpleNamespace(**args))
        return code, out.getvalue()

    # -- the index ----------------------------------------------------------

    def test_two_index_uploads_are_refused(self):
        write_run(self.tmp, "a", [([0.1] * 3, EMPTY, 200)], layer="aa")
        write_run(self.tmp, "b", [([0.1] * 3, EMPTY, 200)], layer="bb")
        code, text = self.compare("a", "b")
        self.assertEqual(code, 2, text)
        self.assertIn("aa", text)
        self.assertIn("bb", text)
        self.assertNotIn("1 identical", text)

    def test_an_unknown_index_is_refused(self):
        write_run(self.tmp, "a", [([0.1] * 3, EMPTY, 200)], layer=None)
        write_run(self.tmp, "b", [([0.1] * 3, EMPTY, 200)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 2, text)

    def test_the_flag_compares_other_uploads_and_still_says_so(self):
        write_run(self.tmp, "a", [([0.1] * 3, EMPTY, 200)], layer="aa")
        write_run(self.tmp, "b", [([0.1] * 3, EMPTY, 200)], layer="bb")
        code, text = self.compare("a", "b", ignore_index=True)
        self.assertEqual(code, 0, text)
        self.assertIn("INDEX", text)
        self.assertIn("1 identical", text)

    # -- across a reindex ---------------------------------------------------

    @staticmethod
    def uploaded(shift, callee="g", line=7):
        """One answer as an upload numbers it: `shift` moves every id."""
        sym = lambda n: str(1000 * shift + n)
        obj = str(50 * shift + 1)
        node = lambda n, label: {
            "id": sym(n), "label": label, "symbol_type": "Function", "total_instances": 1,
            "symbol_instances": [{"id": str(9000 * shift + n), "symbol": sym(n),
                                  "object_id": obj, "project_id": str(shift),
                                  "instance_type": "definition", "line": line + n}]}
        return {"nodes": [node(1, "f"), node(2, callee)],
                "edges": [{"from": sym(1), "to": sym(2), "from_objects": [obj],
                           "occurrence_count": 1}],
                "has_edges": [{"id": f"has-{sym(1)}-{sym(2)}", "parent": sym(1),
                               "child": sym(2), "parent_instance": "1", "child_instance": "2"}],
                "objects": [{"object_id": obj, "path": "/a.c", "project_id": str(shift)}],
                "edges_truncated": []}

    def test_a_reindex_gives_every_id_anew_and_the_refusal_names_the_flag(self):
        write_run(self.tmp, "a", [([0.1] * 3, self.uploaded(1), 200)], layer="aa")
        write_run(self.tmp, "b", [([0.1] * 3, self.uploaded(2), 200)], layer="bb")
        code, text = self.compare("a", "b")
        self.assertEqual(code, 2, text)
        self.assertIn("--by-label", text)
        code, text = self.compare("a", "b", ignore_index=True)
        self.assertEqual(code, 1, text)
        self.assertIn("1 different", text)

    def test_by_label_the_same_answer_of_two_uploads_is_identical(self):
        write_run(self.tmp, "a", [([0.1] * 3, self.uploaded(1), 200)], layer="aa")
        write_run(self.tmp, "b", [([0.1] * 3, self.uploaded(2), 200)], layer="bb")
        code, text = self.compare("a", "b", by_label=True)
        self.assertEqual(code, 0, text)
        self.assertIn("INDEX", text)
        self.assertIn("--by-label", text)
        self.assertIn("1 identical", text)

    def test_by_label_another_symbol_is_a_difference_named_by_its_label(self):
        write_run(self.tmp, "a", [([0.1] * 3, self.uploaded(1), 200)], layer="aa")
        write_run(self.tmp, "b", [([0.1] * 3, self.uploaded(2, callee="h"), 200)], layer="bb")
        code, text = self.compare("a", "b", by_label=True)
        self.assertEqual(code, 1, text)
        self.assertIn("1 different", text)
        self.assertIn("g (Function)", text)
        self.assertIn("h (Function)", text)

    def test_by_label_what_is_no_id_is_still_compared(self):
        write_run(self.tmp, "a", [([0.1] * 3, self.uploaded(1), 200)], layer="aa")
        write_run(self.tmp, "b", [([0.1] * 3, self.uploaded(2, line=8), 200)], layer="bb")
        code, text = self.compare("a", "b", by_label=True)
        self.assertEqual(code, 1, text)
        self.assertIn("symbol_instances", text)

    def test_one_build_on_two_uploads_differs_by_the_data(self):
        write_run(self.tmp, "a", [([0.1] * 3, self.uploaded(1), 200)], layer="aa")
        write_run(self.tmp, "b", [([0.1] * 3, self.uploaded(2, callee="h"), 200)], layer="bb")
        for label in ("a", "b"):
            path = self.tmp / label / "run.json"
            run = json.loads(path.read_text())
            run["server"]["container_image_id"] = "sha256:one"
            path.write_text(json.dumps(run))
        code, text = self.compare("a", "b", by_label=True)
        self.assertEqual(code, 1, text)
        self.assertIn("1 different", text)
        self.assertNotIn("BETWEEN THE RUNS", text)

    # -- two runs of one build ----------------------------------------------

    def test_two_runs_of_one_build_that_differ_are_not_called_unstable(self):
        write_run(self.tmp, "a", [([0.1] * 3, EMPTY, 200)])
        write_run(self.tmp, "b", [([0.1] * 3, {"nodes": [{"id": "1"}], "edges": []}, 200)])
        for label in ("a", "b"):
            path = self.tmp / label / "run.json"
            run = json.loads(path.read_text())
            run["server"]["container_image_id"] = "sha256:one"
            path.write_text(json.dumps(run))
        code, text = self.compare("a", "b")
        self.assertEqual(code, 0, text)
        self.assertIn("DIFFERS BETWEEN THE RUNS", text)
        self.assertNotIn("UNSTABLE", text)
        self.assertIn("0 unstable, 1 differing between the runs of one build", text)

    # -- what each run was recorded on ---------------------------------------

    def test_the_deployment_and_the_time_after_the_start_are_printed(self):
        dep = {"docker_context": "codevyr", "compose_files": ["compose.yaml"],
               "compose_dir": "/c"}
        write_run(self.tmp, "a", [([0.1] * 3, EMPTY, 200)], deployment=dep)
        write_run(self.tmp, "b", [([0.1] * 3, EMPTY, 200)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 0, text)
        self.assertIn("context codevyr", text)
        self.assertIn("compose.yaml", text)
        self.assertIn("120 s after the server started", text)

    # -- cold and warm -------------------------------------------------------

    def test_cold_and_warm_totals_and_slow_first_runs(self):
        entries = [([6.0, 0.5, 0.4], EMPTY, 200),     # above the 5 s threshold
                   ([16.0, 1.2, 1.1], EMPTY, 200),    # above half of the 30 s timeout
                   ([0.2, 0.1, 0.1], EMPTY, 200)]
        write_run(self.tmp, "a", entries)
        write_run(self.tmp, "b", entries)
        code, text = self.compare("a", "b")
        self.assertEqual(code, 0, text)
        self.assertIn("first runs 22.200 s", text)
        self.assertIn("third runs 1.600 s", text)
        self.assertIn("first run above 5.0 s: 2", text)
        self.assertIn("first run above half of the timeout (15.0 s of 30 s): 1", text)
        self.assertIn("16.000s", text)

    def test_the_threshold_is_a_flag(self):
        write_run(self.tmp, "a", [([6.0, 0.5, 0.4], EMPTY, 200)])
        write_run(self.tmp, "b", [([6.0, 0.5, 0.4], EMPTY, 200)])
        _, text = self.compare("a", "b", cold_threshold=10.0)
        self.assertIn("first run above 10.0 s: 0", text)

    def test_an_unknown_timeout_says_so(self):
        unknown = dict(SETTINGS, ASKL_QUERY_TIMEOUT="unknown", command_flags="unknown")
        write_run(self.tmp, "a", [([0.1] * 3, EMPTY, 200)], settings=unknown)
        write_run(self.tmp, "b", [([0.1] * 3, EMPTY, 200)], settings=unknown)
        _, text = self.compare("a", "b", ignore_settings=True)
        self.assertIn("timeout not known", text)

    # -- failed queries ------------------------------------------------------

    def test_a_timed_out_query_is_listed_as_failed_not_as_a_difference(self):
        write_run(self.tmp, "a", [([0.1] * 3, EMPTY, 200)])
        write_run(self.tmp, "b", [([30.0, 30.0, 30.0], b"statement timeout", 504)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 1, text)
        self.assertIn("FAILED in B (HTTP 504)", text)
        self.assertNotIn("DIFFERENT", text)
        self.assertIn("1 failed", text)
        self.assertIn("b: failed (status not 200): 1", text)

    # -- capped answers ------------------------------------------------------

    def test_a_capped_answer_that_differs_is_its_own_class_and_does_not_fail(self):
        capped_a = {"nodes": [{"id": "1"}], "edges": [], "incomplete": True, "truncated": True}
        capped_b = {"nodes": [{"id": "2"}], "edges": [], "incomplete": True, "truncated": True}
        write_run(self.tmp, "a", [([0.1] * 3, capped_a, 200)])
        write_run(self.tmp, "b", [([0.1] * 3, capped_b, 200)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 0, text)
        self.assertIn("CAPPED, differs", text)
        self.assertIn("1 capped (differs)", text)
        self.assertNotIn("DIFFERENT", text)

    def test_capped_in_one_run_only_still_fails(self):
        capped = {"nodes": [{"id": "1"}], "edges": [], "incomplete": True}
        whole = {"nodes": [{"id": "2"}], "edges": []}
        write_run(self.tmp, "a", [([0.1] * 3, capped, 200)])
        write_run(self.tmp, "b", [([0.1] * 3, whole, 200)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 1, text)
        self.assertIn("DIFFERENT", text)

    def test_an_answer_with_paged_edges_is_capped(self):
        # `edges_truncated` (a node's edges are paged) carries no warning,
        # but what the node shows comes from a read cut unordered.  Taken from
        # `mod("amdgpu") { { "spinlock_t" } }`, runs
        # remote-0.5.0-rc3-after-deploy and remote-0.5.0-rc4-after-deploy:
        # the paged node's occurrences are those its cut read returned.
        def answer(count):
            return {"nodes": [{"id": "210458715678"}, {"id": "210454149852"}],
                    "edges": [{"from": "210458715678", "to": "210454149852",
                               "kinds": ["reads"], "occurrence_count": count}],
                    "warnings": [], "truncated": True, "total_symbols": 131,
                    "edges_truncated": ["210458715678"]}
        write_run(self.tmp, "a", [([0.1] * 3, answer(7886), 200)])
        write_run(self.tmp, "b", [([0.1] * 3, answer(7770), 200)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 0, text)
        self.assertIn("CAPPED, differs", text)
        self.assertNotIn("DIFFERENT", text)

    def test_each_way_of_being_cut_counts_in_either_run(self):
        cuts = {"incomplete": {"incomplete": True},
                "edges_truncated": {"edges_truncated": ["1"]}}
        for x, cut_a in cuts.items():
            for y, cut_b in cuts.items():
                with self.subTest(a=x, b=y):
                    tmp = self.tmp / f"{x}-{y}"
                    write_run(tmp, "a", [([0.1] * 3, {"nodes": [{"id": "1"}], **cut_a}, 200)])
                    write_run(tmp, "b", [([0.1] * 3, {"nodes": [{"id": "2"}], **cut_b}, 200)])
                    code, text = self.compare("a", "b", runs_dir=str(tmp))
                    self.assertEqual(code, 0, text)
                    self.assertIn("1 capped (differs)", text)

    def test_an_answer_that_is_not_cut_is_not_capped(self):
        for flags in ({"truncated": False}, {"edges_truncated": []}, {"incomplete": False}):
            with self.subTest(flags=flags):
                self.assertFalse(answers.capped({"nodes": [], **flags}))

    def test_only_the_first_symbols_shown_is_not_a_capped_read(self):
        # `truncated` alone: every symbol was found and the first are shown,
        # in order; a difference under it is a difference.
        a = {"nodes": [{"id": "1"}], "edges": [], "truncated": True}
        b = {"nodes": [{"id": "2"}], "edges": [], "truncated": True}
        write_run(self.tmp, "a", [([0.1] * 3, a, 200)])
        write_run(self.tmp, "b", [([0.1] * 3, b, 200)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 1, text)
        self.assertIn("DIFFERENT", text)

    def test_paged_edges_in_one_run_only_still_fails(self):
        cut = {"nodes": [{"id": "1"}], "edges": [], "edges_truncated": ["1"]}
        whole = {"nodes": [{"id": "2"}], "edges": [], "edges_truncated": []}
        write_run(self.tmp, "a", [([0.1] * 3, cut, 200)])
        write_run(self.tmp, "b", [([0.1] * 3, whole, 200)])
        code, text = self.compare("a", "b")
        self.assertEqual(code, 1, text)
        self.assertIn("DIFFERENT", text)


class Respelled(unittest.TestCase):
    """A corpus line respelled by a language unit is paired with its old
    spelling by an explicit file, and nothing else about the comparison
    changes: only the query's own text, where an answer quotes it, is read
    without the relationship words and braces the respelling moved."""

    OLD, NEW = 'file("f") has { "x" }', 'file("f") { has "x" }'

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.pairs = self.tmp / "respelled.txt"
        self.pairs.write_text(f"# set | old | new\nhot | {self.OLD} | {self.NEW}\n")

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def run_pair(self, answer_a, answer_b, respelled=True):
        for label in ("a", "b"):
            shutil.rmtree(self.tmp / label, ignore_errors=True)
        write_run(self.tmp, "a", [([0.1] * 3, answer_a, 200)])
        write_run(self.tmp, "b", [([0.1] * 3, answer_b, 200)])
        for label, text in (("a", self.OLD), ("b", self.NEW)):
            meta_path = self.tmp / label / "run.json"
            meta = json.loads(meta_path.read_text())
            meta["queries"][0]["query"] = text
            meta_path.write_text(json.dumps(meta))
        args = dict(runs_dir=str(self.tmp), a="a", b="b", verbose=False, ignore_settings=False,
                    ignore_index=False, cold_threshold=5.0,
                    respelled=str(self.pairs) if respelled else None)
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = answers.cmd_compare(types.SimpleNamespace(**args))
        return code, out.getvalue()

    @staticmethod
    def answer(statement_text, message_quote, node="1"):
        return {"nodes": [{"id": node, "query_statements": [
                    {"start": 3, "end": 9, "text": statement_text}]}],
                "edges": [],
                "warnings": [{"message": f"at least 2 symbols in `{message_quote}`: narrow it",
                              "location": {"Span": [0, 9]}, "line": message_quote}]}

    def test_without_the_file_the_two_spellings_are_two_queries(self):
        code, text = self.run_pair(EMPTY, EMPTY, respelled=False)
        self.assertEqual(code, 1, text)
        self.assertIn("MISSING", text)

    def test_the_old_line_is_compared_with_the_new_one(self):
        code, text = self.run_pair(EMPTY, EMPTY)
        self.assertEqual(code, 0, text)
        self.assertIn("1 identical", text)
        self.assertIn("1 respelled", text)
        self.assertNotIn("MISSING", text)

    def test_the_query_an_answer_quotes_is_read_without_the_moved_words(self):
        a = self.answer('"x" ', 'file("f") has { "x" }')
        b = self.answer('has "x" ', 'file("f") { has "x" }')
        code, text = self.run_pair(a, b)
        self.assertEqual(code, 0, text)
        self.assertIn("1 identical", text)

    def test_anything_else_that_differs_is_a_difference(self):
        # Another node.
        code, text = self.run_pair(self.answer('"x" ', "x"), self.answer('has "x" ', "x", "2"))
        self.assertEqual(code, 1, text)
        self.assertIn("DIFFERENT", text)
        # Another name quoted.
        code, text = self.run_pair(self.answer('"x" ', "x"), self.answer('has "y" ', "x"))
        self.assertEqual(code, 1, text)
        self.assertIn("DIFFERENT", text)


class AnotherPrefix(unittest.TestCase):
    """Two runs that sent one corpus line with different text in front of it
    (`project("linux") ` before unit L2b, `context project("linux"); ` after)
    are compared relative to the line: the spans an answer quotes shifted
    back, a node's statements named by where they start, the prefix cut off
    the lines and quotations that begin with it."""

    LINE = '"kfree" { }'
    OLD, NEW = 'project("linux") ', 'context project("linux"); '

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def answer(self, prefix, statement_text, message=None):
        n = len(prefix)
        quoted = (message or "at least 2 symbols in `{}`").format(prefix + self.LINE)
        return {"nodes": [{"id": "1", "query_statements": [
                    {"start": 0 if prefix == self.OLD else n,
                     "end": n + len(self.LINE), "text": statement_text}]}],
                "edges": [],
                "warnings": [{"message": quoted if prefix == self.OLD else
                              quoted.replace(prefix, ""),
                              "location": {"Span": [0 if prefix == self.OLD else n,
                                                    n + len(self.LINE)]},
                              "line_col": {"Span": [[1, 1 if prefix == self.OLD else n + 1],
                                                    [1, n + len(self.LINE) + 1]]},
                              "line": prefix + self.LINE}]}

    def run_pair(self, answer_a, answer_b):
        write_run(self.tmp, "a", [([0.1] * 3, answer_a, 200)])
        write_run(self.tmp, "b", [([0.1] * 3, answer_b, 200)])
        for label, prefix in (("a", self.OLD), ("b", self.NEW)):
            meta_path = self.tmp / label / "run.json"
            meta = json.loads(meta_path.read_text())
            meta["queries"][0]["query"] = self.LINE
            meta["queries"][0]["sent"] = prefix + self.LINE
            meta_path.write_text(json.dumps(meta))
        args = dict(runs_dir=str(self.tmp), a="a", b="b", verbose=False, ignore_settings=False,
                    ignore_index=False, cold_threshold=5.0, respelled=None)
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            code = answers.cmd_compare(types.SimpleNamespace(**args))
        return code, out.getvalue()

    def test_the_same_answer_behind_another_prefix_is_identical(self):
        code, text = self.run_pair(self.answer(self.OLD, self.OLD + self.LINE),
                                   self.answer(self.NEW, self.LINE))
        self.assertIn("1 identical, 0 different", text)
        self.assertIn("1 sent with another prefix", text)

    def test_another_answer_behind_another_prefix_still_differs(self):
        code, text = self.run_pair(
            self.answer(self.OLD, self.OLD + self.LINE),
            self.answer(self.NEW, self.LINE, message="nothing matched `{}`"))
        self.assertIn("0 identical, 1 different", text)


class Record(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.saved_timeout = ap.HTTP_TIMEOUT_S

    def tearDown(self):
        shutil.rmtree(self.tmp)
        ap.HTTP_TIMEOUT_S = self.saved_timeout

    def record(self, post, pause=0.0):
        args = types.SimpleNamespace(runs_dir=str(self.tmp), label="r", sets="hot",
                                     project="linux", server="https://example.invalid",
                                     pause=pause)
        ident = {"server": args.server, "settings": SETTINGS,
                 "deployment": {"docker_context": "codevyr", "compose_files": ["compose.yaml"],
                                "compose_dir": "/c"}}
        sleeps = []
        out = io.StringIO()
        with mock.patch.object(ap, "server_identity", lambda a: ident), \
                mock.patch.object(ap, "index_identity", lambda a: {"root_layer_hash": "aa"}), \
                mock.patch.object(ap, "read_queries", lambda s: ['"a"', '"b"']), \
                mock.patch.object(ap, "post_query", post), \
                mock.patch.object(answers.time, "sleep", sleeps.append), \
                contextlib.redirect_stdout(out):
            code = answers.cmd_record(args)
        meta = json.loads((self.tmp / "r" / "run.json").read_text())
        return code, meta, sleeps, out.getvalue()

    def test_the_run_says_what_it_was_recorded_on(self):
        timeouts = []

        def post(server, text):
            timeouts.append(ap.HTTP_TIMEOUT_S)
            return 200, b'{"nodes": []}', 0.1

        code, meta, sleeps, _ = self.record(post)
        self.assertEqual(code, 0)
        self.assertEqual(meta["server"]["deployment"]["docker_context"], "codevyr")
        # The client waits longer than the server's 30 s, and not the old 200 s.
        self.assertEqual(set(timeouts), {ap.client_timeout_s(SETTINGS)})
        self.assertEqual(meta["client_timeout_s"], ap.client_timeout_s(SETTINGS))
        self.assertEqual(meta["pause_s"], 0.0)
        self.assertEqual(sleeps, [])

    def test_the_pause_falls_between_queries(self):
        code, meta, sleeps, _ = self.record(lambda s, t: (200, b"{}", 0.1), pause=2.5)
        self.assertEqual(code, 0)
        # Two queries, three requests each: one pause between them, none
        # between the runs of one query (they measure first and repeat).
        self.assertEqual(sleeps, [2.5])
        self.assertEqual(meta["pause_s"], 2.5)

    def test_a_client_side_timeout_is_recorded_not_fatal(self):
        def post(server, text):
            raise socket.timeout("timed out")

        code, meta, _, text = self.record(post)
        self.assertEqual(code, 0, text)
        self.assertEqual(len(meta["queries"]), 2)
        self.assertEqual(meta["queries"][0]["status"], 0)
        body = (self.tmp / "r" / "answers" / "hot-00.json").read_text()
        self.assertIn("timed out", body)


if __name__ == "__main__":
    unittest.main()
