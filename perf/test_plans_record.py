"""`plans.py record --anchors X`: a partial record, with stubs for the
server, the log and psql (as the reviewer's review-n/demo/partial.py).

    cd perf && python3 -m unittest
"""

import contextlib
import io
import json
import shutil
import tempfile
import types
import unittest
from pathlib import Path

import askl_perf as ap
import plans


class PartialRecord(unittest.TestCase):
    ANCHOR = "more-instances"

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.expected = self.tmp / "plans.expected.json"
        shutil.copyfile(plans.EXPECTED, self.expected)
        self.old = json.loads(self.expected.read_text())
        self.saved = (plans.EXPECTED, plans.collect, plans.statistics,
                      ap.server_identity, ap.index_identity)
        plans.EXPECTED = self.expected
        old = self.old
        # The anchor's plans exactly as recorded.
        plans.collect = lambda args, anchors, save_dir: {
            a["name"]: {"request": old["anchors"][a["name"]]["request"], "skipped": [],
                        "shapes": {s: dict(e, ms=[1.0], occurrences=1)
                                   for s, e in old["anchors"][a["name"]]["shapes"].items()}}
            for a in anchors}
        self.now = {t: dict(v) for t, v in old["statistics"].items()}
        plans.statistics = lambda compose_dir, tables: {
            t: self.now[t] for t in sorted(set(tables)) if t in self.now}
        ap.server_identity = lambda args: {}
        ap.index_identity = lambda args: {}

    def tearDown(self):
        (plans.EXPECTED, plans.collect, plans.statistics,
         ap.server_identity, ap.index_identity) = self.saved
        shutil.rmtree(self.tmp)

    def record(self) -> int:
        anchors = [a for a in plans.read_anchors() if a["name"] == self.ANCHOR]
        args = types.SimpleNamespace(anchors=self.ANCHOR, compose_dir=".")
        with contextlib.redirect_stdout(io.StringIO()), \
                contextlib.redirect_stderr(io.StringIO()):
            return plans.cmd_record(args, anchors, None)

    def touched(self) -> set:
        return set(t for e in self.old["anchors"][self.ANCHOR]["shapes"].values()
                   for t in e["relations"])

    def test_the_anchor_touches_fewer_tables_than_the_file_records(self):
        # Otherwise the tests below prove nothing.
        self.assertLess(self.touched(), set(self.old["statistics"]))

    def test_nothing_changed_records_and_keeps_every_tables_statistics(self):
        self.assertEqual(self.record(), 0)
        doc = json.loads(self.expected.read_text())
        self.assertEqual(doc["statistics"], self.old["statistics"])
        self.assertEqual(set(doc["anchors"]), set(self.old["anchors"]))

    def test_an_untouched_tables_statistics_changed_records(self):
        untouched = sorted(set(self.old["statistics"]) - self.touched())[0]
        self.now[untouched]["reltuples"] += 1
        self.assertEqual(self.record(), 0)
        doc = json.loads(self.expected.read_text())
        # The kept anchors were taken under the stored statistics: kept.
        self.assertEqual(doc["statistics"][untouched], self.old["statistics"][untouched])

    def test_a_touched_tables_statistics_changed_is_refused(self):
        before = self.expected.read_text()
        touched = sorted(self.touched())[0]
        self.now[touched]["reltuples"] += 1
        self.assertEqual(self.record(), 2)
        self.assertEqual(self.expected.read_text(), before)


if __name__ == "__main__":
    unittest.main()
