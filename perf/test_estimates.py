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
            self.assertEqual(estimates.work_violations(r), [], r["line"])
            self.assertIsNone(estimates.law3_violation(r), r["line"])
        # What the reads walked (unit E8): parsed, one atom per arm.
        walked = [r for r in with_estimate if "walked" in r]
        self.assertGreater(len(walked), 5)
        self.assertTrue(any(r["read"].startswith("S") for r in walked))
        for r in walked:
            self.assertEqual(len(r["walked"]), len(r["work"]), r["line"])
            self.assertEqual(len(r["arms"]), len(r["work"]), r["line"])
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

    def test_what_was_walked_is_checked_against_the_work(self):
        text = "\n".join([
            # Measured and walked alike; a guess against a walk: q-error 150 / 3.
            "R1 = read %3 driver=walk from=%1 work=37/500000,~150/500000 kept=? "
            "known=guess,unknown actual=3 walked=37/500000,3/500000 : runtime",
            "     arm refs kind=extent budget=500000 visits=Reference",
            "     arm has kind=extent budget=500000 visits=Instance",
            # A measured work the walk contradicts.
            "R2 = read %3 driver=walk from=%1 work=37/500000 kept=? known=measured,unknown "
            "actual=3 walked=36/500000 : whole",
            "     arm refs kind=extent budget=500000 visits=Reference",
            # A bound below a walk that stopped at its budget.
            "R3 = read %3 driver=walk from=%1 work=..9/30000 kept=? known=bound,unknown "
            "actual=3 walked=30001../30000 : whole",
            "     arm refs kind=target budget=30000 visits=Reference",
            # Law 3: along containment only, kept above walked.
            "R4 = read %3 driver=walk from=%1 work=~1/500000 kept=? known=guess,unknown "
            "actual=4 walked=3/500000 : runtime",
            "     arm has kind=extent budget=500000 visits=Instance",
            # A stopped walk beside a guess (no q-error); `?` for an arm that walked nothing.
            "R5 = read %3 driver=walk from=%1 work=~2/500000,~2/500000 kept=? known=guess,unknown "
            "actual=9 walked=500001../500000,?/500000 : runtime",
            "     arm refs kind=extent budget=500000 visits=Reference",
            "     arm has kind=extent budget=500000 visits=Instance",
        ])
        rows = rows_of(text)
        self.assertEqual([r["arms"] for r in rows],
                         [["refs", "has"], ["refs"], ["refs"], ["has"], ["refs", "has"]])
        self.assertEqual([len(estimates.work_violations(r)) for r in rows], [0, 1, 1, 0, 0])
        self.assertEqual([bool(estimates.law3_violation(r)) for r in rows],
                         [False, False, False, True, False])
        self.assertEqual(estimates.work_q_errors(rows[0]), [(50.0, 2, 150, 3)])
        self.assertEqual(estimates.work_q_errors(rows[4]), [])
        self.assertEqual(estimates.guessed_stopped(rows[4]), 1)
        s = estimates.summary(rows)
        self.assertEqual((s["with_walked"], s["walked_arms"], s["walked_stopped"]), (5, 6, 2))
        self.assertEqual(estimates.report(rows), 1)
        self.assertEqual(estimates.report([rows[0], rows[4]]), 0)

    def test_walked_must_have_one_atom_per_arm(self):
        rows = rows_of("R1 = read %3 driver=walk from=%1 work=1/500000,2/500000 kept=? "
                       "known=measured,unknown walked=1/500000 : whole")
        self.assertIn("one atom per arm", rows[0]["error"])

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
