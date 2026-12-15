//! The answer's edges are read among the nodes it shows (unit UE1).
//!
//! What the answer shows is decided once, in the engine, after the
//! statements: at most `symbol_cap` symbols of each statement
//! ([`crate::statement::Shown`]).  The edge reads are given the instances of
//! the shown symbols only.  So the nodes do not change and no edge between
//! shown nodes disappears; a source's window of `edge_cap` references is no
//! longer filled by references to symbols that are never shown, so an edge
//! can gain occurrences, a pair can appear, and a "more references" mark can
//! go.
//!
//! These tests read an answer the way the response assembly does: among the
//! symbols [`ExecutionResult::shown`] names.
//!
//! On the escalation fixture: `hub` (symbol 5, instance 4001) references
//! `t_1`..`t_4` (symbols 501..504, in that `ref_id` order); `spoke` (6)
//! references `t_1`.  On the containment fixture: the directory (instance
//! 501), the file `/main.go` (symbol 51, instance 510) and the module
//! `testmodule` (symbol 1, instance 10) all span `[0, 1000)` of one object;
//! `foo`, `bar`, `baz` (symbols 2, 3, 4, instances 20, 30, 40) lie inside.

use std::collections::{BTreeMap, BTreeSet};

use crate::statement::{ExecutionResult, Shown};
use crate::test_util::{
    run_query_with_caps, run_query_with_caps_unrecorded, TEST_INPUT_CONTAINMENT,
    TEST_INPUT_ESCALATION,
};
use index::symbols::SymbolInstanceId;

/// The reference edges the response ships: (from symbol, to symbol) pairs
/// between shown symbols, with how many occurrences each carries.
fn shown_pairs(res: &ExecutionResult, shown: &Shown) -> BTreeMap<(i64, i64), usize> {
    let mut pairs = BTreeMap::new();
    for (from, to, _) in res.edges.0.iter() {
        let (f, t) = (from.symbol_id.0, to.symbol_id.0);
        if shown.contains(f) && shown.contains(t) {
            *pairs.entry((f, t)).or_insert(0) += 1;
        }
    }
    pairs
}

/// The shown symbols whose out-edges the edge cap cut ("more references").
fn shown_marks(res: &ExecutionResult, shown: &Shown) -> BTreeSet<i64> {
    res.edges_truncated
        .iter()
        .map(|s| s.0)
        .filter(|s| shown.contains(*s))
        .collect()
}

/// The containment edges the response ships: (parent, child) instance
/// pairs between shown symbols.
fn shown_containment(res: &ExecutionResult, shown: &Shown) -> BTreeSet<(i64, i64)> {
    res.has_edges
        .0
        .iter()
        .filter(|e| shown.contains(e.parent.0) && shown.contains(e.child.0))
        .map(|e| (e.parent_instance.into(), e.child_instance.into()))
        .collect()
}

fn instances(res: &ExecutionResult) -> Vec<SymbolInstanceId> {
    res.nodes.as_vec()
}

fn shown(res: &ExecutionResult) -> BTreeSet<i64> {
    res.shown.symbols().iter().copied().collect()
}

/// (1) A source whose window of `edge_cap` references is filled by
/// references to a symbol the answer does not show.  `g"t_*"` shows only
/// `t_1` under a symbol cap of one, `"t_3"` shows `t_3`; `hub`'s references
/// in `ref_id` order are `t_1`, `t_2`, `t_3`, `t_4`.  Read among every
/// instance of the answer, a window of two holds `t_1` and the hidden `t_2`:
/// `hub` is marked "more references" and its edge to the shown `t_3` is not
/// drawn.  Read among the shown symbols, the window holds `t_1` and `t_3`:
/// both edges are drawn and nothing is left to page.
#[test]
fn a_window_filled_by_hidden_symbols_no_longer_hides_a_shown_edge() {
    let res = run_query_with_caps(TEST_INPUT_ESCALATION, r#""hub"; "t_3"; g"t_*""#, 1, 2);

    // Premise: the answer holds every t_i, and shows t_1 and t_3 only.
    let all: BTreeSet<i64> = res.nodes.0.iter().map(|n| n.symbol.id).collect();
    assert_eq!(
        all,
        BTreeSet::from([5, 501, 502, 503, 504]),
        "premise: the statements keep hub and every t_i"
    );
    assert_eq!(
        shown(&res),
        BTreeSet::from([5, 501, 503]),
        "premise: one symbol of each statement is shown"
    );
    assert!(res.shown.truncated(), "premise: g\"t_*\" had more than one");

    assert_eq!(
        shown_pairs(&res, &res.shown),
        BTreeMap::from([((5, 501), 1), ((5, 503), 1)]),
        "hub's edges to both shown targets are drawn"
    );
    assert!(
        shown_marks(&res, &res.shown).is_empty(),
        "hub has two references to shown symbols, within the edge cap of \
         two: nothing is left to page, got {:?}",
        shown_marks(&res, &res.shown)
    );
}

/// (2) No shown edge disappears.  Over the queries of the edge-cap tests and
/// a few more, under every pair of small caps: the nodes are those of the
/// answer without a symbol cap; every (from, to) pair the answer read among
/// all of its instances draws between shown symbols is drawn, with at least
/// as many occurrences; a shown symbol is marked "more references" only if
/// it was marked before; the containment among shown symbols is the same.
#[test]
fn no_shown_edge_disappears_when_edges_are_read_among_the_shown_nodes() {
    let cases: &[(&str, &str)] = &[
        (TEST_INPUT_ESCALATION, r#""hub"; g"t_*""#),
        (TEST_INPUT_ESCALATION, r#""hub"; "t_3"; g"t_*""#),
        (TEST_INPUT_ESCALATION, r#"g"in_*" { "lock" }"#),
        (TEST_INPUT_ESCALATION, r#""lock" { }"#),
        (
            TEST_INPUT_ESCALATION,
            r#"g"t_*"; "hub"; "spoke"; "mac"; "selfy""#,
        ),
        (TEST_INPUT_ESCALATION, r#"g"*_1"; g"t_*"; "hub""#),
        (
            TEST_INPUT_CONTAINMENT,
            r#""testmodule" ; file("/main.go") ; "testmodule.foo""#,
        ),
        (
            TEST_INPUT_CONTAINMENT,
            r#"g"testmodule*" ; file("/main.go")"#,
        ),
    ];
    let mut capped_any = false;
    let mut problems = Vec::new();
    for (fixture, query) in cases {
        for edge_cap in [0usize, 1, 2] {
            let free = run_query_with_caps_unrecorded(fixture, query, 0, edge_cap);
            for symbols in [1usize, 2, 3] {
                let capped = run_query_with_caps_unrecorded(fixture, query, symbols, edge_cap);
                let at = format!("`{query}` symbols={symbols} edge_cap={edge_cap}");
                capped_any |= capped.shown.truncated();
                if instances(&capped) != instances(&free) {
                    problems.push(format!("{at}: the nodes changed"));
                    continue;
                }
                // The answer without a symbol cap, read among what this cap
                // shows: what was shipped before edges were read among the
                // shown nodes.
                let s = &capped.shown;
                let (was, now) = (shown_pairs(&free, s), shown_pairs(&capped, s));
                for (pair, count) in &was {
                    match now.get(pair) {
                        None => problems.push(format!("{at}: lost the edge {pair:?}")),
                        Some(n) if n < count => problems.push(format!(
                            "{at}: the edge {pair:?} went from {count} to {n} occurrences"
                        )),
                        _ => {}
                    }
                }
                let (was, now) = (shown_marks(&free, s), shown_marks(&capped, s));
                if !now.is_subset(&was) {
                    problems.push(format!("{at}: marks {was:?} became {now:?}"));
                }
                let (was, now) = (shown_containment(&free, s), shown_containment(&capped, s));
                if !was.is_subset(&now) {
                    problems.push(format!("{at}: containment {was:?} became {now:?}"));
                }
            }
        }
    }
    assert!(
        capped_any,
        "premise: some query must show fewer symbols than it keeps"
    );
    assert!(problems.is_empty(), "{problems:#?}");
}

/// (3) The containment tie-break among the shown nodes.  The module and the
/// file span the same range, so the container of `foo` is chosen by how many
/// of the answer's nodes each holds: the file holds the functions, the
/// module holds them and the file.  With fewer candidates both counts
/// shrink alike, so the file still wins while it is shown.  When the file is
/// in the answer but not shown, the container drawn is the tightest SHOWN
/// one, the module: read among every instance, the file won and the edge was
/// then dropped, leaving `foo` with no container at all.
#[test]
fn equal_spans_pick_the_tightest_shown_container() {
    let foo_parent = |res: &ExecutionResult| -> Option<i64> {
        res.has_edges
            .0
            .iter()
            .filter(|e| res.shown.contains(e.parent.0) && res.shown.contains(e.child.0))
            .find(|e| e.child_instance == SymbolInstanceId::new(20))
            .map(|e| e.parent_instance.into())
    };

    // The file is shown: it wins the tie with or without a symbol cap, though
    // the cap hides bar and baz, which both containers held.
    const SHOWN: &str = r#""testmodule" ; file("/main.go") ; g"testmodule.*""#;
    let free = run_query_with_caps(TEST_INPUT_CONTAINMENT, SHOWN, 0, 0);
    let capped = run_query_with_caps(TEST_INPUT_CONTAINMENT, SHOWN, 1, 0);
    assert_eq!(
        shown(&free),
        BTreeSet::from([1, 51, 2, 3, 4]),
        "premise: every symbol is shown without a cap"
    );
    assert_eq!(
        shown(&capped),
        BTreeSet::from([1, 51, 2]),
        "premise: the cap shows foo of the three functions"
    );
    assert_eq!(foo_parent(&free), Some(510), "the file holds foo, uncapped");
    assert_eq!(
        foo_parent(&capped),
        Some(510),
        "the file holds foo when bar and baz are hidden"
    );

    // The file is in the answer and hidden (one statement keeps the module
    // and the file; the module sorts first): foo is held by the module.
    const HIDDEN: &str = r#""testmodule" or file("/main.go") ; g"testmodule.*""#;
    let res = run_query_with_caps(TEST_INPUT_CONTAINMENT, HIDDEN, 1, 0);
    let all: BTreeSet<i64> = res.nodes.0.iter().map(|n| n.symbol.id).collect();
    assert!(
        all.contains(&51) && all.contains(&1),
        "premise: the answer holds the file and the module, got {all:?}"
    );
    assert_eq!(
        shown(&res),
        BTreeSet::from([1, 2]),
        "premise: the module and foo are shown, the file is not"
    );
    assert_eq!(
        foo_parent(&res),
        Some(10),
        "the tightest shown container holds foo"
    );
}

/// (4) THE BUDGET IS SAID AT THE WORDS OF THE STATEMENT IT CUT, with that
/// statement's own counts.  `g"t_*"` keeps four symbols and shows `t_1` by
/// its cap of one, and `t_3`, which `"t_3"` shows: two of four.  `"hub"` and
/// `"t_3"` are within their cap and say nothing.  The note is not a cut
/// read: nothing says the answer is incomplete.
#[test]
fn the_budget_is_said_at_the_statement_it_cut() {
    use crate::diagnostic::DiagnosticKind;
    let query = r#""hub"; "t_3"; g"t_*""#;
    let res = run_query_with_caps_unrecorded(TEST_INPUT_ESCALATION, query, 1, 0);
    let budget: Vec<_> = res
        .warnings
        .iter()
        .filter(|w| w.kind == DiagnosticKind::Budget)
        .collect();
    assert_eq!(budget.len(), 1, "{:#?}", res.warnings);
    let w = budget[0];
    assert_eq!(w.span.as_str(), r#"g"t_*""#);
    assert_eq!(w.start(), query.find("g\"").unwrap());
    assert_eq!(
        w.message,
        "2 of 4 symbols in `g\"t_*\"` are shown — narrow with a type filter \
         (`{ func }`), `hide(...)`, `project(...)`, or fewer hops"
    );
    assert!(
        res.warnings
            .iter()
            .all(|w| w.kind != DiagnosticKind::Truncation),
        "a budget is not a cut read: {:#?}",
        res.warnings
    );

    // Two statements cut: one note each, in the order they are written.
    let query = r#"g"t_*"; g"*_1""#;
    let res = run_query_with_caps_unrecorded(TEST_INPUT_ESCALATION, query, 1, 0);
    let at: Vec<&str> = res
        .warnings
        .iter()
        .filter(|w| w.kind == DiagnosticKind::Budget)
        .map(|w| w.span.as_str())
        .collect();
    // `g"*_1"` keeps `in_1`, `out_1` and `t_1`.
    assert_eq!(at, vec![r#"g"t_*""#, r#"g"*_1""#], "{:#?}", res.warnings);

    // Within the cap: no note.
    let res = run_query_with_caps_unrecorded(TEST_INPUT_ESCALATION, query, 0, 0);
    assert!(
        res.warnings
            .iter()
            .all(|w| w.kind != DiagnosticKind::Budget),
        "{:#?}",
        res.warnings
    );
}
