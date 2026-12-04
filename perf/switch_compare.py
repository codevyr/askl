#!/usr/bin/env python3
"""Two `answers.py` runs of one image, the compiled core's switch off and on
(unit A5), compared as far as the rule of A5 reaches without an oracle.

    switch_compare.py <off-label> <on-label> [--runs-dir DIR] [--noise S] [--ratio R]

The runs are recorded with `answers.py record` against the same server,
restarted between them with `ASKL_COMPILE_CORE=off` and without it (the
switch is on by default since unit A6; `off` goes away with unit A7).  Per query
(matched by set and position) the rows are the (node, instance) pairs of the
answer and "cut" is its `incomplete` flag; each query is:

  equal               same rows, same cut
  old cut, superset   the switch-off answer is cut and every one of its rows
                      is in the switch-on answer
  old cut, differs    the switch-off answer is cut and the switch-on answer
                      lacks some of its rows (both are cut reads; without an
                      oracle the rule cannot say more)
  (d) old whole, new cut   rejected by the rule
  FINDING             anything else (both whole and different, ...)

Notices (the warnings' messages) are compared apart, by family: `too many
results` said only with the switch off against `at least N` only with it on;
the worklist's failed-`some` note; its "matched symbols, but none of them
relate to"; anything else is listed.  Then the warm (third-run) times: every
query whose two times differ by more than `--noise` seconds and `--ratio`,
the worst ratio, and every time above 0.5 s.  Standard-library Python 3.
"""

import argparse
import sys

import answers


def rows(answer) -> set:
    return {(n["id"], i["id"]) for n in answer.get("nodes") or []
            for i in n.get("symbol_instances") or []}


def cut(answer) -> bool:
    return bool(answer.get("incomplete"))


def notices(answer) -> set:
    return {w["message"] for w in answer.get("warnings") or []}


def family(message: str) -> str:
    if message.startswith("too many results"):
        return "too many results"
    if message.startswith("at least ") or message.startswith("none found in "):
        return "at least N"
    if "found nothing that relates to" in message:
        return "failed-some note"
    if "matched symbols, but none of them" in message:
        return "none of them relate to"
    return "other"


def classify(off, on) -> str:
    a, b = rows(off), rows(on)
    if a == b and cut(off) == cut(on):
        return "equal"
    if cut(off):
        return "old cut, superset" if a <= b else "old cut, differs"
    if cut(on):
        return "(d) old whole, new cut"
    return "FINDING"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("off")
    parser.add_argument("on")
    parser.add_argument("--runs-dir", default=answers.DEFAULT_RUNS)
    parser.add_argument("--noise", type=float, default=0.02,
                        help="seconds two warm times may differ by as noise (%(default)s)")
    parser.add_argument("--ratio", type=float, default=1.2,
                        help="ratio two warm times may differ by as noise (%(default)s)")
    args = parser.parse_args()
    off = {q["name"]: q for q in answers.load_run(args.runs_dir, args.off)["queries"]}
    on = {q["name"]: q for q in answers.load_run(args.runs_dir, args.on)["queries"]}
    classes, fams, other, slow, worst = {}, {}, [], [], (0.0, None)
    for name in off:
        if name not in on:
            print(f"MISSING in {args.on}: {name}")
            continue
        x, y = off[name], on[name]
        if x["status"] != 200 or y["status"] != 200:
            c = f"status {x['status']} / {y['status']}"
        else:
            c = classify(x["answer"], y["answer"])
            for m in notices(x["answer"]) ^ notices(y["answer"]):
                side = "off" if m in notices(x["answer"]) else "on"
                f = family(m)
                fams.setdefault((f, side), []).append(name)
                if f == "other":
                    other.append(f"{name} [{side}] {m[:160]}")
        classes.setdefault(c, []).append(f"{name} {x['query']}")
        t0, t1 = x["warm_s"], y["warm_s"]
        ratio = t1 / t0 if t0 > 0 else float("inf")
        if abs(t1 - t0) > args.noise and max(ratio, 1 / ratio if ratio else 0) > args.ratio:
            slow.append((ratio, name, x["query"], t0, t1))
        if max(t0, t1) > 0.5 and (ratio, name, x["query"], t0, t1) not in slow:
            slow.append((ratio, name, x["query"], t0, t1))
        if ratio > worst[0]:
            worst = (ratio, f"{name} {x['query']} {t0:.3f} -> {t1:.3f} s")
    print(f"{args.off} (off) vs {args.on} (on): {len(off)} queries")
    for c, names in sorted(classes.items()):
        print(f"  {c}: {len(names)}")
        if c != "equal":
            for n in names:
                print(f"      {n}")
    print("notices said by one side only, by family (queries):")
    for (f, side), names in sorted(fams.items()):
        print(f"  {f} [{side} only]: {len(names)} e.g. {names[:3]}")
    for o in other:
        print(f"    {o}")
    print(f"warm times beyond noise ({args.noise} s and x{args.ratio}) or above 0.5 s:")
    print(f"  {'off s':>7} {'on s':>7} {'on/off':>7}  query")
    for ratio, name, query, t0, t1 in sorted(slow, key=lambda s: -s[0]):
        print(f"  {t0:7.3f} {t1:7.3f} {ratio:7.2f}  {name} {query}")
    print(f"worst ratio on/off: {worst[0]:.2f} ({worst[1]})")
    return 1 if any(c.startswith(("(d)", "FINDING")) for c in classes) else 0


if __name__ == "__main__":
    sys.exit(main())
