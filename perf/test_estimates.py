"""`estimates.py`'s parser and check, on the engine's explain snapshots
(`askld/explain/*.explain`) and on lines made to break it.

    cd perf && python3 -m unittest test_estimates
"""

import unittest
from pathlib import Path

import estimates

SNAPSHOTS = Path(__file__).resolve().parent.parent / "askld" / "explain"


def rows_of(text: str, name: str = "q") -> list:
    rows = estimates.placed_reads(text)
    for r in rows:
        r.update(query_name=name, query=name)
    return rows


class Snapshots(unittest.TestCase):
    def test_every_snapshot_read_parses_and_holds(self):
        files = sorted(SNAPSHOTS.glob("*.explain"))
        self.assertGreaterEqual(len(files), 30)
        rows = []
        for path in files:
            rows.extend(rows_of(path.read_text(), path.stem))
        with_estimate = [r for r in rows if "known" in r]
        self.assertGreater(len(with_estimate), 50)
        self.assertTrue(any(r["read"].startswith("S") for r in with_estimate))
        self.assertTrue(any("actual" in r for r in with_estimate))
        for r in rows:
            self.assertNotIn("error", r, r["line"])
            self.assertIsNone(estimates.violation(r), r["line"])
        # Only an optional statement's read (`driver=kept`) has none.
        for r in rows:
            if "known" not in r:
                self.assertIn("driver=kept", r["line"])
        s = estimates.summary(rows)
        self.assertEqual(s["reads"], len(rows))
        self.assertGreater(s["kept"].get("measured", 0), 0)


class Lines(unittest.TestCase):
    def test_sizes(self):
        p = estimates.parse_size
        self.assertEqual(p("7"), (7, 7, None))
        self.assertEqual(p("..9"), (0, 9, None))
        self.assertEqual(p("3..9"), (3, 9, None))
        self.assertEqual(p("1001.."), (1001, None, None))
        self.assertEqual(p("~4"), (0, None, 4))
        self.assertEqual(p("5..~40"), (5, None, 40))
        self.assertEqual(p("?"), (0, None, None))
        for bad in ("..", "?~3", "x", "1..2..3", "~", "3~x"):
            with self.assertRaises(ValueError, msg=bad):
                p(bad)
        self.assertEqual(estimates.parse_work("10/30000,~1/500000"),
                         [((10, 10, None), 30000), ((0, None, 1), 500000)])

    def test_a_bound_exceeded_is_a_violation_and_a_lower_end_never(self):
        text = "\n".join([
            "R1 = read %1 driver=own work=5/500000 kept=5 known=measured,measured actual=6 : whole",
            "R2 = read %4 driver=walk from=%1 work=9/500000 kept=..9 known=measured,bound actual=9 : whole",
            "R3 = read %5 driver=walk from=%1 work=9/500000 kept=2..9 known=measured,bound actual=10 : whole",
            "R4 = read %2 driver=own work=?/500000 kept=1001.. known=unknown,atleast actual=3 : runtime",
            "R5 = read %2 driver=own work=5/500000 kept=5 known=measured,measured actual=0 : whole",
        ])
        rows = rows_of(text)
        flagged = [r["read"] for r in rows if estimates.violation(r)]
        self.assertEqual(flagged, ["R1", "R3"])
        self.assertEqual(estimates.report(rows), 1)

    def test_a_guess_is_reported_never_gated(self):
        text = ("R1 = read %1 driver=own work=?/500000 kept=~40 known=unknown,guess actual=10 : runtime\n"
                "R2 = read %3 driver=walk from=%1 work=~1/500000 kept=? known=guess,unknown actual=3 : runtime\n"
                "R3 = read %2 driver=own work=?/500000 kept=5..~40 known=unknown,atleast actual=20 : runtime\n")
        rows = rows_of(text)
        self.assertEqual(estimates.q_error(rows[0]), 4.0)
        self.assertIsNone(estimates.q_error(rows[1]))
        self.assertIsNone(estimates.q_error(rows[2]))
        self.assertEqual(estimates.q_error(rows[2], "atleast"), 2.0)
        self.assertEqual(estimates.report(rows), 0)
        self.assertEqual(estimates.summary(rows)["guessed_work"], 1)

    def test_five_provenances(self):
        p = lambda a: estimates.provenance(estimates.parse_size(a))  # noqa: E731
        self.assertEqual([p(a) for a in ("7", "..9", "3..9", "1001..", "5..~40", "~4", "?")],
                         ["measured", "bound", "bound", "atleast", "atleast", "guess", "unknown"])

    def test_known_must_agree_with_the_atoms(self):
        rows = rows_of("R1 = read %1 driver=own work=5/500000 kept=..5 known=measured,measured actual=1 : whole")
        self.assertIn("disagrees", rows[0]["error"])
        self.assertEqual(estimates.report(rows), 1)

    def test_an_explanation_before_e6_has_reads_without_estimates(self):
        # A placement as a server before unit E6 prints it.
        text = ("placement:\ncore %1 %2 root=%1 why=smallest rows=1\n"
                "R1 = read %1 driver=own : whole\n"
                "R2 = read %3 driver=walk from=%1 : runtime\n"
                "     arm refs kind=extent budget=500000 visits=Reference\n"
                "%5 = read %1 step=own cached_read persistent #40fcba63cf0eafc8 limit=1001 rows=1 : whole\n")
        rows = rows_of(text)
        self.assertEqual([r["read"] for r in rows], ["R1", "R2"])
        s = estimates.summary(rows)
        self.assertEqual((s["reads"], s["no_estimate"]), (2, 2))
        self.assertEqual(estimates.report(rows), 0)


if __name__ == "__main__":
    unittest.main()
