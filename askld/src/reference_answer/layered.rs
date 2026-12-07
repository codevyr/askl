//! THE REFERENCE ANSWER READS THE LAYERS A STATEMENT ACTIVATED (unit L1).
//! A query that makes layers (`search`, `loc`, `layer { }`) is answered by
//! the oracle over the fixture's rows and the rows of the layers an engine
//! run made ([`super::reference_answer_layered`]): the materialisation is
//! trusted, the reduction is the oracle's own.  Each query here is run and
//! held to the oracle: a whole answer equal to it, a cut one within it.

use super::corpus::Case;
use super::differential::{oracle_of_runs, oracle_rows, run_with, within, Answer, Rows};
use super::ReferenceAnswer;
use crate::execution_context::TieOrder;
use crate::test_util::{TEST_INPUT_CONTAINMENT, TEST_INPUT_SEARCH, VERB_TEST};

fn case(fixture: &'static str, query: &'static str, read_cap: Option<usize>) -> Case {
    Case {
        test: "layered",
        fixture,
        query,
        read_cap,
        probe_cap: None,
    }
}

/// The query run, and the oracle over the layers the run made.
fn runs(case: &Case) -> (ReferenceAnswer, Answer) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let index = crate::test_util::get_shared_index(case.fixture).await;
        let on = run_with(index, case, TieOrder::AsWritten, None).await;
        let oracle = oracle_of_runs(case, &[&on])
            .unwrap_or_else(|e| panic!("`{}`: the oracle: {e}", case.query));
        (oracle, on.unwrap())
    })
}

/// The answer is whole and the oracle's; the oracle's rows.
fn whole_and_the_oracles(fixture: &'static str, query: &'static str) -> Rows {
    let (oracle, on) = runs(&case(fixture, query, None));
    let want = oracle_rows(&oracle);
    assert!(!on.cut, "`{query}`: the answer is cut: {on:?}");
    assert_eq!(
        within(&on.rows, &want, true),
        None,
        "`{query}`: the answer is not the oracle's"
    );
    want
}

fn rows_of(rows: &Rows) -> impl Iterator<Item = i64> + '_ {
    rows.values().flatten().copied()
}

/// A core with a search, two searches in one tree, a search whose matches
/// nothing holds, and a search under a parent that names nothing: the
/// oracle answers each, and the whole answer is its.
#[test]
fn a_query_with_a_search_is_answered_by_the_oracle() {
    let mut matched = 0;
    for query in [
        r#"func("fn_basic") { search("foo") }"#,
        r#"search("foo") { "fn_basic" }"#,
        r#"search("hello foo") { search("foo") }"#,
        r#"file("/p1/chain.go") { search("zk4") }"#,
        r#"func("fn_many") { search("nosuchtext") }"#,
        r#"func("fn_basic") { search("foo") where project("search_proj_1") }"#,
        r#"{ search("zqx") }"#,
        r#"search("foo")"#,
    ] {
        let rows = whole_and_the_oracles(TEST_INPUT_SEARCH, query);
        matched += usize::from(rows_of(&rows).any(|r| r < 0));
    }
    assert!(matched >= 4, "{matched} queries show an ephemeral row");
}

/// A CUT SEARCH UNDER A NAME (unit C3): at read cap 2,
/// `search("foo") { "fn_basic" }` is whole and empty ("none of them also
/// relate"): the core's read reads the search's layer by its layers.  The
/// oracle's answer, uncapped, is the same: no match of `foo` lies in or
/// refers to `fn_basic` and is held by a `fn_basic` row at once, so no row
/// of either statement takes part in a full match.
#[test]
fn the_known_difference_is_decided_by_the_oracle() {
    let (oracle, on) = runs(&case(
        TEST_INPUT_SEARCH,
        r#"search("foo") { "fn_basic" }"#,
        Some(2),
    ));
    let want = oracle_rows(&oracle);
    assert!(!on.cut, "{on:?}");
    assert_eq!(within(&on.rows, &want, true), None, "compiled {on:?}");
    // The uncapped run agrees with the oracle too.
    let (uncapped, on) = runs(&case(
        TEST_INPUT_SEARCH,
        r#"search("foo") { "fn_basic" }"#,
        None,
    ));
    assert_eq!(oracle_rows(&uncapped), want);
    assert_eq!(within(&on.rows, &want, true), None, "compiled uncapped");
}

/// Layers in sequence: a later top-level statement sees an earlier one's
/// layer (its `"foo"` matches the earlier layer's instance of `foo`), an
/// earlier one does not see a later one's, and a statement with a layer of
/// its own reads it beside an earlier one's.
#[test]
fn a_later_statement_sees_an_earlier_statements_layer() {
    let foo_rows = |query: &str, rows: &Rows| -> Vec<i64> {
        let at = query.find(r#""foo""#).unwrap();
        rows.iter()
            .filter(|((start, _), _)| *start == at)
            .flat_map(|(_, r)| r.iter().copied())
            .collect()
    };
    let later = r#"layer { ephemeral_instance(symbol_id=1, object_id=1, start=905, end=919, instance_type=1) }; "foo""#;
    let rows = whole_and_the_oracles(VERB_TEST, later);
    assert!(
        foo_rows(later, &rows).iter().any(|&r| r < 0),
        "the later `\"foo\"` shows the earlier layer's row: {rows:?}"
    );
    let earlier = r#""foo"; layer { ephemeral_instance(symbol_id=1, object_id=1, start=905, end=919, instance_type=1) }"#;
    let rows = whole_and_the_oracles(VERB_TEST, earlier);
    let foo = foo_rows(earlier, &rows);
    assert!(
        !foo.is_empty() && foo.iter().all(|&r| r > 0),
        "the earlier `\"foo\"` shows no row of the later layer: {rows:?}"
    );
    for (fixture, query) in [
        (
            VERB_TEST,
            r#"layer { ephemeral_instance(symbol_id=1, object_id=1, start=905, end=919, instance_type=1) }; "foo" { has layer { ephemeral_instance(symbol_id=4, object_id=1, start=911, end=912, instance_type=1) } }"#,
        ),
        (
            TEST_INPUT_SEARCH,
            r#"search("zk4"); file("/p1/chain.go") { search("zk5") }"#,
        ),
    ] {
        whole_and_the_oracles(fixture, query);
    }
}

/// A `loc` with a neighbour, and alone.
#[test]
fn a_query_with_a_loc_is_answered_by_the_oracle() {
    for query in [
        r#""wrap_loc_target" { loc("main.c", 1) }"#,
        r#""/main.c" { has loc("main.c", 2) }"#,
        r#""foo" { loc("main.c", 2) }"#,
        r#"loc("main.c", 1)"#,
    ] {
        whole_and_the_oracles(VERB_TEST, query);
    }
}

/// A `layer { }` literal with a neighbour, an ephemeral reference a later
/// statement's relation reads, and a literal held by a module.
#[test]
fn a_query_with_a_layer_literal_is_answered_by_the_oracle() {
    for (fixture, query) in [
        (
            VERB_TEST,
            r#""foo" { has layer { ephemeral_instance(symbol_id=4, object_id=1, start=911, end=912, instance_type=1) } }"#,
        ),
        (
            VERB_TEST,
            r#""foo" { layer { ephemeral_instance(symbol_id=1, object_id=1, start=50000, end=50100, instance_type=1) } }"#,
        ),
        (
            VERB_TEST,
            r#"layer { ephemeral_ref(to_symbol=4, from_object=1, start=915, end=916) }; "foo" { "tar" }"#,
        ),
        (
            TEST_INPUT_CONTAINMENT,
            r#"mod("testmodule") { layer { ephemeral_instance(symbol_id=2, object_id=1, start=50, end=250, instance_type=1) } }"#,
        ),
    ] {
        whole_and_the_oracles(fixture, query);
    }
}

/// A label that names a layer's rows, used by a later statement.
#[test]
fn a_label_of_a_layers_rows_is_answered_by_the_oracle() {
    let mut shown = 0;
    for query in [
        r#"quiet @x search("zk4"); file("/p1/chain.go") { #x }"#,
        r#"quiet @x search("foo"); func("fn_basic") { #x }"#,
        r#"quiet @x search("foo"); #x { "fn_basic" }"#,
    ] {
        let rows = whole_and_the_oracles(TEST_INPUT_SEARCH, query);
        shown += usize::from(rows_of(&rows).any(|r| r < 0));
    }
    assert!(shown >= 1, "{shown} label uses show a layer's row");
}

/// A union of a label and a source (unit X2's shapes).
#[test]
fn a_union_of_a_label_and_a_source_is_answered_by_the_oracle() {
    for (fixture, query) in [
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "h14"; file("/p1/chain.go") { search("zk4") union #x }"#,
        ),
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "fn_basic"; func("fn_many") { search("zqx") union #x }"#,
        ),
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "h14"; file("/p1/chain.go") { (search("zk4") union #x) where func }"#,
        ),
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "h14"; all union #x union search("zk4") { "h14" }"#,
        ),
        (
            VERB_TEST,
            r#"quiet @x "foo"; "wrap_loc_target" { loc("main.c", 1) union #x }"#,
        ),
        (
            VERB_TEST,
            r#"quiet @x "foo"; "foo" { #x union layer { ephemeral_instance(symbol_id=1, object_id=1, start=50000, end=50100, instance_type=1) } }"#,
        ),
    ] {
        whole_and_the_oracles(fixture, query);
    }
}

/// A query without a layer reads exactly what it did: the oracle given no
/// layers is the plain oracle.
#[test]
fn a_query_without_a_layer_is_the_plain_oracle() {
    for query in [r#""fn_basic""#, r#"func("fn_many") { "fn_basic" }"#] {
        let (oracle, on) = runs(&case(TEST_INPUT_SEARCH, query, None));
        assert!(on.layers.is_empty());
        assert_eq!(
            oracle,
            super::reference_answer(TEST_INPUT_SEARCH, query).unwrap()
        );
    }
}
