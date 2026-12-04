//! A MATERIALISED SOURCE GIVES ITS LAYER'S ROWS (unit C3).  With the switch
//! of unit A4 on, a statement whose sources are materialised (`search(…)`,
//! `loc(…)`, `layer { … }`) takes its rows from the layer its tree made in
//! phase M, read under its own words before the tree is placed, and a core
//! holding it is compiled.
//!
//! The oracle reads no layer ([`super::reference_answer`] says
//! `NotSupported`), so each query here is held to the worklist alone: run
//! with the switch on and off, the two answers are the same rows, cut or
//! whole alike, and with the switch on no core falls back to the worklist.

use super::corpus::Case;
use super::differential::{run_with, within, Answer};
use crate::execution_context::TieOrder;
use crate::test_util::{TEST_INPUT_CONTAINMENT, TEST_INPUT_SEARCH, VERB_TEST};

fn case(fixture: &'static str, query: &'static str, read_cap: Option<usize>) -> Case {
    Case {
        test: "layer_cores",
        fixture,
        query,
        read_cap,
        probe_cap: None,
    }
}

/// The query run with the switch on and off.
fn runs(case: &Case) -> (Answer, Answer) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let index = || crate::test_util::get_shared_index(case.fixture);
        let off = run_with(index().await, case, TieOrder::AsWritten, false, None)
            .await
            .unwrap();
        let on = run_with(index().await, case, TieOrder::AsWritten, true, None)
            .await
            .unwrap();
        (on, off)
    })
}

/// The compiled answer is the worklist's: the same rows, cut alike; `cores`
/// cores were compiled and none fell back.
fn same_as_the_worklist(case: &Case, cores: usize) -> (Answer, Answer) {
    let (on, off) = runs(case);
    assert!(
        on.fallbacks.is_empty(),
        "`{}`: a core fell back: {:?}",
        case.query,
        on.fallbacks
    );
    assert_eq!(on.compiled, cores, "`{}`: {on:?}", case.query);
    assert_eq!(on.cut, off.cut, "`{}`: on {on:?} off {off:?}", case.query);
    assert_eq!(
        within(&on.rows, &off.rows, true),
        None,
        "`{}`: on {on:?} off {off:?}",
        case.query
    );
    (on, off)
}

/// A core with a `search` and a named neighbour, from either side, two
/// searches in one core, and a search whose matches nothing holds.
#[test]
fn a_core_with_a_search_is_compiled_and_answers_as_the_worklist() {
    for query in [
        r#"func("fn_basic") { search("foo") }"#,
        r#"func("fn_many") { search("zqx") }"#,
        r#"search("foo") { "fn_basic" }"#,
        r#"search("hello foo") { search("foo") }"#,
        r#"file("/p1/chain.go") { search("zk4") }"#,
        r#"file("/p1/chain.go") { unnest search("zk4") }"#,
        r#"macro("COEXT_ATTR") { search("wq9") }"#,
        r#"func("fn_many") { search("nosuchtext") }"#,
        r#"func("fn_basic") { search("foo") where project("search_proj_1") }"#,
    ] {
        same_as_the_worklist(&case(TEST_INPUT_SEARCH, query, None), 1);
    }
}

/// A search layer larger than what a probe reads (the read cap, here 2) is
/// not bound as ids: the core reads it by its layer.  The answer is the
/// worklist's, cut alike.
#[test]
fn a_core_with_a_large_search_layer_answers_as_the_worklist() {
    for query in [
        r#"func("fn_basic") { search("foo") }"#,
        r#"search("foo") { "fn_basic" }"#,
        r#"func("fn_many") { search("zqx") }"#,
        // Neither side whole (seven `fn_*`, cap 2): the layer, written
        // first, is the root, its own rows read by its layers.
        r#"search("zqx") { func(g"fn_*") }"#,
        r#"func(g"fn_m*") { search("zqx") }"#,
    ] {
        let case = case(TEST_INPUT_SEARCH, query, Some(2));
        let (on, off) = runs(&case);
        assert!(on.fallbacks.is_empty(), "`{query}`: {:?}", on.fallbacks);
        assert_eq!(on.compiled, 1, "`{query}`: {on:?}");
        // Where both are whole they are the same; where the worklist is
        // cut, every compiled row is one of the rows a whole answer has
        // (the run without a cap).
        if !on.cut && !off.cut {
            assert_eq!(on.rows, off.rows, "`{query}`: on {on:?} off {off:?}");
        }
        let whole = runs(&self::case(TEST_INPUT_SEARCH, query, None)).1;
        assert_eq!(
            within(&on.rows, &whole.rows, !on.cut),
            None,
            "`{query}`: on {on:?} uncapped {whole:?}"
        );
    }
}

/// A core with a `loc` and a neighbour.
#[test]
fn a_core_with_a_loc_is_compiled_and_answers_as_the_worklist() {
    for query in [
        r#""wrap_loc_target" { loc("main.c", 1) }"#,
        r#""/main.c" { has loc("main.c", 2) }"#,
        r#""foo" { loc("main.c", 2) }"#,
    ] {
        same_as_the_worklist(&case(VERB_TEST, query, None), 1);
    }
}

/// A core with a `layer { }` literal and a neighbour.
#[test]
fn a_core_with_a_layer_literal_is_compiled_and_answers_as_the_worklist() {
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
            TEST_INPUT_CONTAINMENT,
            r#"mod("testmodule") { layer { ephemeral_instance(symbol_id=2, object_id=1, start=50, end=250, instance_type=1) } }"#,
        ),
    ] {
        same_as_the_worklist(&case(fixture, query, None), 1);
    }
}

/// A lone source statement is no core: its answer is the worklist's.
#[test]
fn a_lone_source_statement_keeps_its_answer() {
    for (fixture, query) in [
        (TEST_INPUT_SEARCH, r#"search("foo")"#),
        (TEST_INPUT_SEARCH, r#"search("foo") union search("bar")"#),
        (TEST_INPUT_SEARCH, r#"{ search("zqx") }"#),
        (VERB_TEST, r#"loc("main.c", 1)"#),
    ] {
        same_as_the_worklist(&case(fixture, query, None), 0);
    }
}

/// WHY NO CORE FALLS BACK FOR A LAYER, AND WHAT STILL FALLS BACK FOR ITS
/// WORDS (unit C3, which deleted the reason `materialised`): over every
/// query of the corpus that the engine accepts, and the shapes written out
/// below,
///
/// 1. a statement that makes a layer has a materialised source: it is
///    given its layer's rows, or its core falls back for its source (a
///    source joined under `union` with a label use or `all`);
/// 2. a statement with no source is one predicate (the compiled read reads
///    it by `StatementPredicate::refinement`) unless it writes the unit `_`
///    beside a name (`"a" _`): the unit is no source and says no predicate,
///    so the statement's words are no one predicate, and a core with it
///    falls back for its words (`why=predicate`).  No query of the corpus
///    writes it.
#[test]
fn a_layer_is_made_by_a_source_and_only_the_unit_beside_a_name_is_no_predicate() {
    use super::corpus::{ADVERSARIAL, CORPUS};
    use crate::plan::{Op, Source};
    let corpus: Vec<&str> = CORPUS
        .iter()
        .chain(ADVERSARIAL.iter())
        .map(|c| c.query)
        .collect();
    let written = [
        r#""a" _"#,
        r#"_ "a""#,
        r#"func("a") _"#,
        r#"_"#,
        r#""a" { _ }"#,
        r#""a" { _ "b" }"#,
        r#"search("abc") _"#,
        r#"func search("abc")"#,
        r#"search("abc") union search("abd")"#,
        r#"loc("main.c", 1) { }"#,
        r#"layer { ephemeral_instance(symbol_id=1, object_id=1, start=0, end=1, instance_type=1) } { }"#,
    ];
    let mut accepted = 0;
    let mut no_predicate: Vec<String> = Vec::new();
    for query in corpus.iter().chain(written.iter()) {
        let Ok(root) = crate::parser::parse(query) else {
            continue;
        };
        let Ok((statements, ir, _)) = crate::plan::build::of_query(&root) else {
            continue;
        };
        accepted += 1;
        for (at, statement) in statements.iter().enumerate() {
            let Some(op) = ir.statement(at + 1) else {
                continue;
            };
            let sources: Vec<Source> = op
                .operands
                .iter()
                .filter_map(|&o| match ir.get(o) {
                    Some(Op::Operand(operand)) => Some(operand.source),
                    _ => None,
                })
                .collect();
            if statement.command().has_layer_spec() {
                assert!(
                    sources.contains(&Source::Materialised),
                    "`{query}`: statement %{} makes a layer and has no materialised source",
                    at + 1
                );
            }
            if sources.is_empty() && statement.predicate().refinement().is_none() {
                let selectors: Vec<_> = statement.command().selectors().collect();
                assert!(
                    selectors.iter().any(|s| s.is_unit()) && selectors.iter().any(|s| !s.is_unit()),
                    "`{query}`: statement %{} has no source, writes no unit beside a name, \
                     and is not one predicate",
                    at + 1
                );
                no_predicate.push(query.to_string());
            }
        }
    }
    assert!(accepted > 1000, "{accepted} queries accepted");
    for query in &no_predicate {
        assert!(
            written.contains(&query.as_str()),
            "the corpus writes `{query}`"
        );
    }
    assert!(
        !no_predicate.is_empty(),
        "the unit beside a name is one predicate now"
    );
}

/// What still falls back for its words: a core with a statement that writes
/// the unit `_` beside a name.  Its answer is the worklist's.
#[test]
fn the_unit_beside_a_name_falls_back_for_its_words() {
    let case = case(crate::test_util::TEST_INPUT_A, r#""main" _ { "a" }"#, None);
    let (on, off) = runs(&case);
    assert!(
        matches!(
            on.fallbacks.as_slice(),
            [crate::statement::compiled::FallbackWhy::Predicate { .. }]
        ),
        "{on:?}"
    );
    assert_eq!(on.compiled, 0, "{on:?}");
    assert_eq!((on.rows, on.cut), (off.rows, off.cut));
}

/// What still falls back for a source: a statement that joins sources of
/// two kinds under one `union` (here a materialised source and a label
/// use).  Its answer is the worklist's.
#[test]
fn sources_of_two_kinds_under_one_union_fall_back() {
    let case = case(
        TEST_INPUT_SEARCH,
        r#"quiet @x "fn_basic"; func("fn_many") { search("zqx") union #x }"#,
        None,
    );
    let (on, off) = runs(&case);
    assert!(
        matches!(
            on.fallbacks.as_slice(),
            [crate::statement::compiled::FallbackWhy::Source { .. }]
        ),
        "{on:?}"
    );
    assert_eq!((on.rows, on.cut), (off.rows, off.cut));
}
