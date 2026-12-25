//! The normal form and the verdict against the direct evaluation of the
//! expression as written, on every pair summary there is.

use super::generated::{deep, depth_two, shallow};
use super::*;
use crate::edge::EdgeExpr;

use EdgeAtom::{Calls, Declares, Has, Holds, Refs, Takes, Writes};

fn a(atom: EdgeAtom) -> EdgeAst {
    EdgeAst::atom(atom)
}

fn not(e: EdgeAst) -> EdgeAst {
    EdgeAst::not(e)
}

fn and(x: EdgeAst, y: EdgeAst) -> EdgeAst {
    EdgeAst::and(x, y)
}

fn or(x: EdgeAst, y: EdgeAst) -> EdgeAst {
    EdgeAst::or(x, y)
}

fn summary(rows: &[(i16, i16)], contained: bool) -> PairSummary {
    let mut s = rows
        .iter()
        .map(|(roles, relation)| PairSummary::row(*roles, *relation))
        .reduce(PairSummary::add);
    if contained {
        s = Some(s.map_or(PairSummary::containment(), |s| {
            s.add(PairSummary::containment())
        }));
    }
    s.expect("a pair is drawn with something")
}

/// Every expression the Rust tests decide: the shallow and depth-two sets
/// whole, and deep ones (depth up to six).
fn expressions() -> Vec<EdgeAst> {
    let mut all = shallow();
    all.extend(depth_two());
    all.extend(deep(3_000, 6, 0x5eed));
    all
}

#[test]
fn there_are_127_pair_summaries_and_each_is_what_its_rows_make() {
    let all: Vec<PairSummary> = PairSummary::all().collect();
    assert_eq!(all.len(), 127);
    // Every summary is made by rows (and containment), and rows make only
    // summaries in the set.
    for s in &all {
        let mut rows: Vec<(i16, i16)> = Vec::new();
        for (atom, role) in [(Calls, 1), (Writes, 2), (Takes, 4)] {
            if s.has(atom) {
                rows.push((role, 0));
            }
        }
        if s.unstated() {
            rows.push((0, 0));
        }
        if s.has(Declares) {
            rows.push((0, 1));
        }
        if s.has(Holds) {
            rows.push((0, 2));
        }
        assert_eq!(summary(&rows, s.has(Has)), *s, "{s}");
    }
    // No pattern outside the set: the empty one, `refs` alone, a role
    // without `refs`.
    assert_eq!(PairSummary::from_bits(0), None);
    assert_eq!(PairSummary::from_bits(Refs.bit()), None);
    assert_eq!(PairSummary::from_bits(Calls.bit()), None);
    assert_eq!(PairSummary::from_bits(PairSummary::UNSTATED), None);
}

#[test]
fn a_row_is_read_as_a_row_test_reads_it() {
    // A role on a relation row is not read: a relation row is no token.
    assert_eq!(PairSummary::row(1, 2), PairSummary::row(0, 2));
    // A relation this engine does not know is an ordinary reference.
    assert_eq!(PairSummary::row(0, 9), PairSummary::row(0, 0));
    // A role nobody can ask for is no role: the row is unstated.
    assert!(PairSummary::row(64, 0).unstated());
    assert!(!PairSummary::row(1, 0).unstated());
    assert!(PairSummary::row(3, 0).has(Calls) && PairSummary::row(3, 0).has(Writes));
}

#[test]
fn a_role_is_true_if_stated_unknown_if_some_row_states_nothing_else_false() {
    let stated = summary(&[(1, 0)], false);
    let silent = summary(&[(0, 0)], false);
    let other = summary(&[(2, 0)], false);
    let held = summary(&[(0, 2)], true);
    assert_eq!(stated.atom(Calls), Kleene::True);
    assert_eq!(silent.atom(Calls), Kleene::Unknown);
    assert_eq!(other.atom(Calls), Kleene::False);
    assert_eq!(held.atom(Calls), Kleene::False);
    // A relationship is a fact: never unknown.
    for s in PairSummary::all() {
        for atom in [Has, Refs, Declares, Holds] {
            assert_ne!(s.atom(atom), Kleene::Unknown);
        }
    }
    // Stated and unstated rows together: the stated one decides.
    assert_eq!(summary(&[(1, 0), (0, 0)], false).atom(Calls), Kleene::True);
}

#[test]
fn the_normal_form_gives_every_pair_the_verdict_of_the_expression_as_written() {
    let mut comparisons = 0usize;
    for e in expressions() {
        let nf = EdgeNf::of(&e);
        for s in PairSummary::all() {
            assert_eq!(s.verdict(&nf), e.eval(s), "`{e}` -> `{nf}` on {s}");
            comparisons += 1;
        }
    }
    assert!(comparisons > 3_500_000, "{comparisons}");
}

#[test]
fn the_normal_form_is_idempotent_and_its_written_form_is_equivalent() {
    for e in expressions() {
        let nf = EdgeNf::of(&e);
        let back = nf.to_ast();
        assert_eq!(EdgeNf::of(&back), nf, "`{e}` -> `{nf}`");
        for s in PairSummary::all() {
            assert_eq!(back.eval(s), e.eval(s), "`{e}` -> `{back}` on {s}");
        }
    }
}

#[test]
fn the_normal_form_has_its_shape() {
    for e in expressions() {
        let nf = EdgeNf::of(&e);
        let conjs = nf.conjunctions();
        assert!(!conjs.is_empty());
        assert!(
            conjs.windows(2).all(|w| w[0] < w[1]),
            "sorted, each once: `{nf}`"
        );
        for conj in conjs {
            assert!(!(conj.positive().is_empty() && conj.negative().is_empty()));
            // `refs` beside every positive role.
            if conj.positive().has_role() {
                assert!(conj.positive().contains(Refs), "`{nf}`");
            }
        }
    }
    // `not` pushed to the words, `and` over `or`.
    let e = not(and(a(Calls), or(a(Has), not(a(Writes)))));
    assert_eq!(
        EdgeNf::of(&e).to_string(),
        "not calls or (refs and writes and not has)"
    );
    assert_eq!(
        EdgeNf::of(&and(a(Calls), a(Writes))).to_string(),
        "refs and calls and writes"
    );
}

#[test]
fn the_forbidden_rewrites_are_not_made() {
    let silent = summary(&[(0, 0)], false);
    // `calls or not calls` is not every pair: unknown where nothing is
    // stated.
    let tautology = EdgeNf::of(&or(a(Calls), not(a(Calls))));
    assert_eq!(tautology.conjunctions().len(), 2);
    assert_eq!(silent.verdict(&tautology), Kleene::Unknown);
    // `not calls` is not `writes or takes`: true of containment alone.
    let not_calls = EdgeNf::of(&not(a(Calls)));
    assert_eq!(not_calls.to_string(), "not calls");
    assert_eq!(
        PairSummary::containment().verdict(&not_calls),
        Kleene::True,
        "containment included (decision 8)"
    );
    assert_eq!(silent.verdict(&not_calls), Kleene::Unknown);
    // `calls or (calls and writes)` is not absorbed.
    assert_eq!(
        EdgeNf::of(&or(a(Calls), and(a(Calls), a(Writes))))
            .conjunctions()
            .len(),
        2
    );
}

#[test]
fn never_true_conjunctions_are_found_also_as_one_disjunct() {
    let found = |e: EdgeAst| {
        EdgeNf::of(&e)
            .never_true()
            .iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        found(and(a(Calls), not(a(Refs)))),
        ["refs and calls and not refs"]
    );
    assert_eq!(found(and(a(Has), not(a(Has)))), ["has and not has"]);
    // Never true, though unknown where nothing is stated.
    assert_eq!(
        found(and(a(Calls), not(a(Calls)))),
        ["refs and calls and not calls"]
    );
    // A pair is drawn with something.
    assert_eq!(
        found(and(
            and(not(a(Has)), not(a(Refs))),
            and(not(a(Declares)), not(a(Holds)))
        ))
        .len(),
        1
    );
    // One disjunct of a larger expression.
    assert_eq!(
        found(or(a(Has), and(a(Takes), not(a(Refs))))),
        ["refs and takes and not refs"]
    );
    // These can be true.
    for e in [
        not(a(Calls)),
        or(a(Calls), not(a(Calls))),
        and(a(Refs), not(a(Calls))),
        and(a(Calls), a(Writes)),
        and(a(Declares), a(Holds)),
        and(a(Calls), a(Has)),
        and(a(Has), not(a(Refs))),
    ] {
        assert!(found(e.clone()).is_empty(), "`{e}`");
    }
}

/// THE FOUR REASONS ARE EVERY REASON: over every conjunction there is
/// (every pair of word sets, 2^14), the classifier names a reason exactly
/// for those no pair summary makes true, and each reason is what it says.
#[test]
fn a_reason_is_named_exactly_for_the_conjunctions_that_are_never_true() {
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for pos in 0..0x80u8 {
        for neg in 0..0x80u8 {
            let conj = Conj {
                pos: AtomSet(pos),
                neg: AtomSet(neg),
            };
            if pos == 0 && neg == 0 {
                continue;
            }
            let never = PairSummary::all().all(|p| conj.verdict(p) != Kleene::True);
            let reason = conj.never_true_because();
            assert_eq!(never, reason.is_some(), "`{conj}`: {reason:?}");
            let Some(reason) = reason else { continue };
            match reason {
                NeverTrue::Both(atom) => {
                    assert!(
                        conj.pos.contains(atom) && conj.neg.contains(atom),
                        "`{conj}`"
                    )
                }
                NeverTrue::RoleIsAReference(role) => assert!(
                    role.is_role() && conj.pos.contains(role) && conj.neg.contains(Refs),
                    "`{conj}`"
                ),
                NeverTrue::NoRelationship => assert!(
                    pos == 0
                        && [Has, Refs, Declares, Holds]
                            .iter()
                            .all(|r| conj.neg.contains(*r)),
                    "`{conj}`"
                ),
                NeverTrue::EveryRoleExcluded => assert!(
                    [Calls, Writes, Takes].iter().all(|r| conj.neg.contains(*r))
                        && !conj.pos.has_role(),
                    "`{conj}`"
                ),
            }
            *seen
                .entry(format!("{reason:?}").split('(').next().unwrap().to_string())
                .or_default() += 1;
        }
    }
    assert_eq!(seen.len(), 4, "every reason occurs: {seen:?}");
    // The owner's three examples, and the fourth.
    let reason = |e: EdgeAst| {
        EdgeNf::of(&e)
            .never_true()
            .first()
            .and_then(|c| c.never_true_because())
    };
    assert_eq!(
        reason(and(a(Calls), not(a(Refs)))),
        Some(NeverTrue::RoleIsAReference(Calls))
    );
    assert_eq!(
        reason(and(a(Calls), not(a(Calls)))),
        Some(NeverTrue::Both(Calls))
    );
    assert_eq!(
        reason(and(
            and(not(a(Has)), not(a(Refs))),
            and(not(a(Declares)), not(a(Holds)))
        )),
        Some(NeverTrue::NoRelationship)
    );
    assert_eq!(
        reason(and(
            and(a(Refs), not(a(Calls))),
            and(not(a(Writes)), not(a(Takes)))
        )),
        Some(NeverTrue::EveryRoleExcluded)
    );
}

/// The rows a pair expression's pairs are made of: every word's, a role's
/// by every ordinary reference, and every row where a conjunction requires
/// nothing.
#[test]
fn a_pair_expression_reads_the_rows_its_pairs_are_made_of() {
    let reads = |e: EdgeAst| EdgeNf::of(&e).reads();
    let ordinary = Edge::references(RefTest::ORDINARY);
    assert_eq!(reads(and(a(Calls), a(Writes))), ordinary);
    assert_eq!(reads(and(a(Refs), not(a(Calls)))), ordinary);
    assert_eq!(reads(and(a(Has), not(a(Refs)))), Edge::HAS | ordinary);
    assert_eq!(reads(not(a(Calls))), Edge::ALL);
    assert_eq!(
        reads(and(a(Holds), not(a(Declares)))),
        Edge::references(
            RefTest::relation(Relation::Holds).or(RefTest::relation(Relation::Declares))
        )
    );
}

#[test]
fn the_classes_are_what_must_be_read() {
    let class = |e: EdgeAst| EdgeNf::of(&e).class();
    let calls = Edge::references(RefTest::stating(Roles::CALL).unwrap());
    assert_eq!(
        class(or(a(Calls), a(Has))),
        EdgeClass::Row(calls | Edge::HAS)
    );
    assert_eq!(
        class(or(a(Calls), a(Refs))),
        EdgeClass::Row(Edge::references(RefTest::ORDINARY))
    );
    assert_eq!(class(and(a(Calls), a(Writes))), EdgeClass::Group);
    assert_eq!(class(and(a(Refs), not(a(Calls)))), EdgeClass::Group);
    assert_eq!(class(and(a(Calls), a(Has))), EdgeClass::TwoTable);
    assert_eq!(class(and(a(Has), not(a(Refs)))), EdgeClass::TwoTable);
    // Read so (stage 29, point 1: cost, not meaning): a conjunction with no
    // positive word.
    assert_eq!(class(not(a(Calls))), EdgeClass::TwoTable);
    // Read so: row and group disjuncts.
    assert_eq!(
        class(or(a(Has), and(a(Refs), not(a(Calls))))),
        EdgeClass::Group
    );
}

/// Every expression the engine builds today, as in
/// `reference_test::tests::every_buildable_expression`.
fn every_buildable_expression() -> Vec<EdgeExpr> {
    let words = [Has, Refs, Declares, Holds, Calls, Writes, Takes, Takes];
    let mut all = Vec::new();
    for subset in 0u32..(1 << words.len()) {
        let expr = (0..words.len())
            .filter(|i| subset & (1 << i) != 0)
            .map(|i| EdgeExpr::row(words[i].edge()))
            .reduce(EdgeExpr::or)
            .unwrap_or(EdgeExpr::row(Edge::ALL));
        all.push(expr);
    }
    all.push(EdgeExpr::row(Edge::EVERY_REFERENCE));
    all
}

/// The rows of the reference table a summary stands for, one per fact.
fn rows_of(s: PairSummary) -> Vec<(i16, i16)> {
    let mut rows = Vec::new();
    for (atom, role) in [(Calls, 1), (Writes, 2), (Takes, 4)] {
        if s.has(atom) {
            rows.push((role, 0));
        }
    }
    if s.unstated() {
        rows.push((0, 0));
    }
    if s.has(Declares) {
        rows.push((0, 1));
    }
    if s.has(Holds) {
        rows.push((0, 2));
    }
    rows
}

#[test]
fn today_s_row_tests_are_class_zero_and_true_exactly_where_a_row_passes() {
    for expr in every_buildable_expression() {
        let edge = expr.row_test();
        let nf = expr.normal_form().expect("every word has a normal form");
        assert_eq!(nf.as_row(), Some(edge), "{edge:?} -> `{nf}`");
        assert_eq!(nf.class(), EdgeClass::Row(edge));
        for s in PairSummary::all() {
            let passes = (edge.has() && s.has(Has))
                || edge.refs().is_some_and(|test| {
                    rows_of(s)
                        .iter()
                        .any(|(roles, relation)| test.admits(*roles, *relation))
                });
            assert_eq!(
                s.verdict(&nf) == Kleene::True,
                passes,
                "{edge:?} -> `{nf}` on {s}"
            );
        }
    }
    // What no word asks for has no normal form.
    assert_eq!(EdgeNf::from_row(Edge::references(RefTest::UNSTATED)), None);
}

#[test]
fn an_or_of_words_is_the_normal_form_of_the_row_test_they_build() {
    for x in EdgeAtom::ALL {
        for y in EdgeAtom::ALL {
            let nf = EdgeNf::of(&or(a(x), a(y)));
            let row = nf.as_row();
            assert_eq!(row, Some(x.edge() | y.edge()), "`{nf}`");
            // The row test's own normal form decides every pair alike (it
            // may have made an absorption: `calls or refs` is `refs`).
            let again = EdgeNf::from_row(row.unwrap()).unwrap();
            for s in PairSummary::all() {
                assert_eq!(s.verdict(&again), s.verdict(&nf), "`{nf}` on {s}");
            }
        }
    }
}

/// THE DRIVER OVER TWO TABLES (unit TT1): one rule, PA2's.  `has` is a
/// positive word and drives (the holders of the child's rows), before a
/// reference word; a conjunction with no positive word (a bare `not calls`)
/// is driven by every row of both tables.  And every pair an expression is
/// true of has a row of its driver: a driver is never narrower than the
/// expression.
#[test]
fn the_driver_of_a_two_table_expression_is_a_positive_word_or_every_row() {
    let driver = |e: EdgeAst| EdgeNf::of(&e).driver();
    assert_eq!(driver(and(a(Calls), a(Has))), Edge::HAS);
    assert_eq!(driver(and(a(Has), not(a(Refs)))), Edge::HAS);
    assert_eq!(driver(not(a(Calls))), Edge::ALL);
    assert_eq!(
        driver(or(a(Has), and(a(Refs), not(a(Calls))))),
        Edge::HAS | Edge::references(RefTest::ORDINARY)
    );
    for e in expressions() {
        let nf = EdgeNf::of(&e);
        if !nf.never_true().is_empty() || nf.class() != EdgeClass::TwoTable {
            continue;
        }
        let d = nf.driver();
        for s in PairSummary::all() {
            if nf.verdict(s) != Kleene::True {
                continue;
            }
            let has_row = (d.has() && s.has(Has))
                || d.refs().is_some_and(|t| {
                    rows_of(s)
                        .iter()
                        .any(|(roles, relation)| t.admits(*roles, *relation))
                });
            assert!(has_row, "`{e}`: driver {d:?} misses the true pair {s}");
        }
    }
}

/// WHAT A TRUE PAIR SHOWS (unit TT1, PA1's decision 5): `has` in a counting
/// conjunction shows the held instances; reference words alone the symbol;
/// a bare `not calls` the symbol where a reference relates the two, the
/// held instances where only containment does; a disjunction the symbol
/// when one of its counting conjunctions shows it.
#[test]
fn a_true_pair_shows_the_held_instances_where_has_is_in_its_conjunction() {
    let shows = |e: EdgeAst, rows: &[(i16, i16)], contained: bool| {
        EdgeNf::of(&e).shows_symbol(summary(rows, contained), false)
    };
    // `has and refs`: held, though a reference names the symbol.
    assert!(!shows(and(a(Has), a(Refs)), &[(1, 0)], true));
    assert!(!shows(and(a(Has), not(a(Refs))), &[], true));
    assert!(!shows(and(a(Calls), a(Has)), &[(1, 0)], true));
    // `refs and not has`: the symbol.
    assert!(shows(and(a(Refs), not(a(Has))), &[(1, 0)], false));
    // A bare `not calls`: by the pair's own lines.
    assert!(shows(not(a(Calls)), &[(2, 0)], true));
    assert!(!shows(not(a(Calls)), &[], true));
    assert!(shows(not(a(Calls)), &[(0, 1)], false));
    // `has or refs` true by both conjunctions: the symbol wins.
    assert!(shows(
        or(a(Has), and(a(Refs), not(a(Calls)))),
        &[(2, 0)],
        true
    ));
    // An unknown pair counts only where `possible`.
    let unknown = summary(&[(0, 0)], true);
    let e = EdgeNf::of(&and(a(Refs), not(a(Calls))));
    assert_eq!(e.verdict(unknown), Kleene::Unknown);
    assert!(!e.shows_symbol(unknown, false));
    assert!(e.shows_symbol(unknown, true));
}
