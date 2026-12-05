//! A MATERIALISED SOURCE GIVES ITS LAYER'S ROWS (unit C3).  With the switch
//! of unit A4 on, a statement whose sources are materialised (`search(…)`,
//! `loc(…)`, `layer { … }`) takes its rows from the layer its tree made in
//! phase M, read under its own words before the tree is placed, and a core
//! holding it is compiled.
//!
//! Each query here is run with the switch on and off: the two answers are
//! the same rows, cut or whole alike, and with the switch on no core falls
//! back to the worklist.  Each is also held to the oracle over the layers
//! the runs made (unit L1, [`held_to_the_oracle`]).

use super::corpus::Case;
use super::differential::{oracle_of_runs, oracle_rows, run_with, within, Answer};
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

/// THE ORACLE OVER THE LAYERS THE RUNS MADE (unit L1): the compiled answer
/// is the oracle's where it is whole and within it where it is cut; the
/// worklist's is the oracle's where it is whole.  (Under a cut the worklist
/// can keep a row on no full match: `agreement.rs`'s pin of
/// `search("foo") { "fn_basic" }` at read cap 2.)
fn held_to_the_oracle(case: &Case, on: &Answer, off: &Answer) {
    let oracle = oracle_of_runs(case, &[&Ok(on.clone()), &Ok(off.clone())])
        .unwrap_or_else(|e| panic!("`{}`: the oracle: {e}", case.query));
    let want = oracle_rows(&oracle);
    assert_eq!(
        within(&on.rows, &want, !on.cut),
        None,
        "`{}`: compiled {on:?}",
        case.query
    );
    if !off.cut {
        assert_eq!(
            within(&off.rows, &want, true),
            None,
            "`{}`: worklist {off:?}",
            case.query
        );
    }
}

/// The compiled answer is the worklist's: the same rows, cut alike; `cores`
/// cores were compiled and none fell back.  Both are held to the oracle.
fn same_as_the_worklist(case: &Case, cores: usize) -> (Answer, Answer) {
    let (on, off) = runs(case);
    held_to_the_oracle(case, &on, &off);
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
        held_to_the_oracle(&case, &on, &off);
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

/// WHY NO CORE FALLS BACK FOR A LAYER OR FOR ITS WORDS (units C3 and X1):
/// over every query of the corpus that the engine accepts, and the shapes
/// written out below,
///
/// 1. a statement that makes a layer has a materialised source: it is
///    given its layer's rows (units C3, X2);
/// 2. a statement with no source is one predicate, which the compiled read
///    reads it by (`StatementPredicate::refinement`).  The one statement
///    that was not, the unit `_` written beside a name, cannot be written
///    since `_` is no word (unit X1): the unit is only the parser's, given
///    to a statement that writes no selector, and never stands beside one.
#[test]
fn a_layer_is_made_by_a_source_and_every_statement_without_one_is_one_predicate() {
    use super::corpus::{ADVERSARIAL, CORPUS};
    use crate::plan::{Op, Source};
    let corpus: Vec<&str> = CORPUS
        .iter()
        .chain(ADVERSARIAL.iter())
        .map(|c| c.query)
        .collect();
    let written = [
        r#""a""#,
        r#"func("a")"#,
        r#"{ "a" }"#,
        r#""a" { }"#,
        r#""a" { { } }"#,
        r#""a" { { } ; "b" }"#,
        r#""a" { "b" }"#,
        r#""a" { func }"#,
        r#""a" { limits(symbols=1) }"#,
        r#""a" { hide("b") }"#,
        r#""a" { unnest }"#,
        r#""a" { some { } }"#,
        r#""a" { forced { } }"#,
        r#"func or "a" { }"#,
        r#"search("abc")"#,
        r#"func search("abc")"#,
        r#"search("abc") union search("abd")"#,
        r#"loc("main.c", 1) { }"#,
        r#"layer { ephemeral_instance(symbol_id=1, object_id=1, start=0, end=1, instance_type=1) } { }"#,
    ];
    let mut accepted = 0;
    let mut wordless = 0;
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
            let selectors: Vec<_> = statement.command().selectors().collect();
            assert!(
                selectors.iter().all(|s| !s.is_unit()) || selectors.len() == 1,
                "`{query}`: statement %{} has the unit beside another selector",
                at + 1
            );
            wordless += usize::from(statement.command().is_unit());
            if sources.is_empty() {
                assert!(
                    statement.predicate().refinement().is_some(),
                    "`{query}`: statement %{} has no source and is not one predicate",
                    at + 1
                );
            }
        }
    }
    assert!(accepted > 1000, "{accepted} queries accepted");
    assert!(wordless > 0, "statements without words were checked");
}

/// A UNION OF SOURCES GIVES THE UNION OF THEIR ROWS (unit X2): a statement
/// that joins a label use and a materialised source under one `union` is
/// given both operands' rows, each read by its own kind's read, and its core
/// is compiled.  Where both answers are whole they are the worklist's: the
/// same rows and the same notices.
#[test]
fn a_union_of_a_label_and_a_layer_is_compiled_and_answers_as_the_worklist() {
    for (fixture, query) in [
        // Both operands give rows the parent holds.
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "h14"; file("/p1/chain.go") { search("zk4") union #x }"#,
        ),
        // The layer gives nothing.
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "h14"; file("/p1/chain.go") { #x union search("nosuchtext") }"#,
        ),
        // The label's rows relate to nothing.
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "fn_basic"; func("fn_many") { search("zqx") union #x }"#,
        ),
        // The union as the parent, emptied by its child.
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "fn_basic"; search("foo") union #x { "fn_basic" }"#,
        ),
        // Its own words after `where` filter both operands.
        (
            TEST_INPUT_SEARCH,
            r#"quiet @x "h14"; file("/p1/chain.go") { (search("zk4") union #x) where func }"#,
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
        let case = case(fixture, query, None);
        let (on, off) = same_as_the_worklist(&case, 1);
        assert!(!on.cut, "`{query}`: {on:?}");
        assert_eq!(on.notices, off.notices, "`{query}`");
    }
}

/// A union whose layer is larger than what a probe reads (the read cap, 2)
/// binds no ids: the statement's predicate in the core's read is its words
/// and "in these layers or one of these label rows".  Every row shown is a
/// row of the whole answer (the run without a cap); where both are whole
/// they are the worklist's.
#[test]
fn a_union_with_a_large_layer_reads_the_layer_or_the_labels_rows() {
    for query in [
        // The layer's rows relate, the label's do not.
        r#"quiet @x "fn_basic"; func("fn_many") { search("zqx") union #x }"#,
        // The label's rows relate, the layer's do not.
        r#"quiet @x "fn_host"; search("zqx") union #x { "gen_out" }"#,
    ] {
        let case = case(TEST_INPUT_SEARCH, query, Some(2));
        let (on, off) = runs(&case);
        held_to_the_oracle(&case, &on, &off);
        assert!(on.fallbacks.is_empty(), "`{query}`: {:?}", on.fallbacks);
        assert_eq!(on.compiled, 1, "`{query}`: {on:?}");
        let whole = runs(&self::case(TEST_INPUT_SEARCH, query, None)).1;
        assert_eq!(
            within(&on.rows, &whole.rows, !on.cut),
            None,
            "`{query}`: on {on:?} uncapped {whole:?}"
        );
        if !on.cut && !off.cut {
            assert_eq!(on.rows, off.rows, "`{query}`: on {on:?} off {off:?}");
        }
        assert!(!on.rows.values().all(|r| r.is_empty()), "`{query}`: {on:?}");
    }
}

/// A union with a CUT label (seven `fn_*`, read cap 2) is cut, as a cut
/// label use is (unit C1): every statement of the core says "at least N",
/// and every row shown is a row of the whole answer.  With a small layer
/// the union's known rows are bound as a test; with a large one the label's
/// known rows are the id half of the predicate.
#[test]
fn a_union_with_a_cut_label_is_cut_and_shows_only_true_rows() {
    for query in [
        r#"quiet @x func(g"fn_*"); file("/p1/chain.go") { search("zk4") union #x }"#,
        r#"quiet @x func(g"fn_*"); func("fn_many") { search("zqx") union #x }"#,
    ] {
        let case = case(TEST_INPUT_SEARCH, query, Some(2));
        let (on, off) = runs(&case);
        held_to_the_oracle(&case, &on, &off);
        assert!(on.fallbacks.is_empty(), "`{query}`: {:?}", on.fallbacks);
        assert_eq!(on.compiled, 1, "`{query}`: {on:?}");
        assert!(on.cut, "`{query}`: {on:?}");
        assert!(
            on.notices
                .iter()
                .any(|n| n.contains("at least") || n.contains("none found")),
            "`{query}`: {on:?}"
        );
        let whole = runs(&self::case(TEST_INPUT_SEARCH, query, None)).1;
        assert_eq!(
            within(&on.rows, &whole.rows, false),
            None,
            "`{query}`: on {on:?} uncapped {whole:?}"
        );
    }
}

/// A UNION WITH `all` IS `all` (unit X2): the statement reads `all`, walked
/// to from its neighbour with its words as the test (unit C2), and its core
/// is compiled.  Its answer is the worklist's.
#[test]
fn a_union_with_all_is_all() {
    for query in [
        r#"quiet @x "h14"; all union #x { "h14" }"#,
        r#"all union search("zk4") { "h14" }"#,
        r#"quiet @x "fn_basic"; (all union #x) where func { "fn_basic" }"#,
        r#"quiet @x "h14"; all union #x union search("zk4") { "h14" }"#,
    ] {
        let case = case(TEST_INPUT_SEARCH, query, None);
        let (on, off) = same_as_the_worklist(&case, 1);
        // The worklist says "`all union #x` matched symbols, but none of
        // them also relate to `"h14"`" beside the rows that relate (its
        // notification of the label use finds none of the label's rows
        // related); the compiled read says nothing it does not.
        assert!(
            on.notices.is_subset(&off.notices),
            "`{query}`: on {on:?} off {off:?}"
        );
    }
}

/// The rows of the top-level statement written at `start`.
fn rows_at(answer: &Answer, start: usize) -> std::collections::BTreeSet<i64> {
    answer
        .rows
        .iter()
        .filter(|((s, _), _)| *s == start)
        .flat_map(|(_, rows)| rows.iter().copied())
        .collect()
}

/// WHY A UNION WITH `all` IS `all` (unit X2): a statement that reads `all`
/// sees the ephemeral rows its other operands hold, so `all` already holds
/// their rows:
///
/// - an ephemeral row a label of an earlier statement gives (a `layer { }`
///   instance) is a row of a later statement's `all`, and the answer of
///   `all union #x { … }` is that of `#x { … }` and `all { … }` together;
/// - a `search` written in the union: `all union search(…) { … }` is
///   `search(…) { … }` and `all { … }` together.
///
/// (Neither ephemeral row holds or refers to anything, so no writable query
/// shows one as the parent `all` is: a `layer { }` row is held by its
/// containers only, and `all` stands at top level.)
#[test]
fn all_sees_the_ephemeral_rows_its_union_operands_hold() {
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let on = |fixture: &'static str, query: &'static str| runs(&case(fixture, query, None)).0;
    let layer = r#"layer { ephemeral_instance(symbol_id=1, object_id=1, start=905, end=919, instance_type=1) }"#;
    let label = format!("quiet @x {layer}; ");
    let start = label.len();
    let all = on(VERB_TEST, leak(format!("{label}all")));
    assert!(rows_at(&all, start).iter().any(|&r| r < 0), "{all:?}");
    for child in [r#""foo.bar""#, r#""/main.c""#, r#"has "foo""#] {
        let union = on(
            VERB_TEST,
            leak(format!("{label}all union #x {{ {child} }}")),
        );
        let operand = on(VERB_TEST, leak(format!("{label}#x {{ {child} }}")));
        let all = on(VERB_TEST, leak(format!("{label}all {{ {child} }}")));
        assert!(
            union.fallbacks.is_empty() && union.compiled == 1,
            "{union:?}"
        );
        let both: std::collections::BTreeSet<i64> = rows_at(&operand, start)
            .union(&rows_at(&all, start))
            .copied()
            .collect();
        assert_eq!(rows_at(&union, start), both, "{child}: union {union:?}");
    }
    let union = on(TEST_INPUT_SEARCH, r#"all union search("zk4") { "h14" }"#);
    let operand = on(TEST_INPUT_SEARCH, r#"search("zk4") { "h14" }"#);
    let all = on(TEST_INPUT_SEARCH, r#"all { "h14" }"#);
    assert!(
        union.fallbacks.is_empty() && union.compiled == 1,
        "{union:?}"
    );
    let both: std::collections::BTreeSet<i64> = rows_at(&operand, 0)
        .union(&rows_at(&all, 0))
        .copied()
        .collect();
    assert_eq!(rows_at(&union, 0), both, "union {union:?}");
}

/// A lone statement that is such a union is no core: its own read and its
/// label give its rows, as without the switch.
#[test]
fn a_lone_union_of_two_kinds_keeps_its_answer() {
    for query in [
        r#"quiet @x "h14"; search("zk4") union #x"#,
        r#"quiet @x "h14"; (search("zk4") union #x) where func"#,
        r#"quiet @x "h14"; all union #x"#,
    ] {
        let case = case(TEST_INPUT_SEARCH, query, None);
        let (on, off) = same_as_the_worklist(&case, 0);
        assert_eq!(on.notices, off.notices, "`{query}`");
    }
}

/// NO CORE FALLS BACK FOR ITS SOURCES (unit X2) OR ITS WORDS (unit X1):
/// over every query of the corpus that the engine accepts and the unions
/// written out below, every statement of a core of two or more is taken by
/// the compiler ([`crate::statement::given::takes`]).
#[test]
fn every_statement_with_sources_is_taken() {
    use super::corpus::{ADVERSARIAL, CORPUS};
    let written = [
        r#"quiet @x "a"; func("b") { search("zqx") union #x }"#,
        r#"quiet @x "a"; func("b") { #x union loc("main.c", 1) }"#,
        r#"quiet @x "a"; "b" { #x union layer { ephemeral_instance(symbol_id=1, object_id=1, start=0, end=1, instance_type=1) } }"#,
        r#"quiet @x "a"; (search("zqx") union #x) where func { "b" }"#,
        r#"quiet @x "a"; all union #x { "b" }"#,
        r#"all union search("zqx") { "b" }"#,
        r#"quiet @x "a"; all union #x union search("qqq") { "b" }"#,
        r#"quiet @x "a"; @y "c"; "b" { #x union #y union search("qqq") }"#,
    ];
    for query in written {
        let root = crate::parser::parse(query).unwrap_or_else(|e| panic!("`{query}`: {e}"));
        if let Err(e) = crate::plan::build::of_query(&root) {
            panic!("`{query}`: {e:?}");
        }
    }
    let mut accepted = 0;
    let mut unions = 0;
    for query in CORPUS
        .iter()
        .chain(ADVERSARIAL.iter())
        .map(|c| c.query)
        .chain(written.iter().copied())
    {
        let Ok(root) = crate::parser::parse(query) else {
            continue;
        };
        let Ok((statements, ir, _)) = crate::plan::build::of_query(&root) else {
            continue;
        };
        accepted += 1;
        let trees: std::collections::BTreeSet<usize> =
            ir.statements().map(|(_, s)| s.tree).collect();
        for tree in trees {
            for (members, _) in crate::plan::place::cores(&ir, tree) {
                if members.len() < 2 {
                    continue;
                }
                for &v in &members {
                    let statement = &statements[v - 1];
                    let kinds: std::collections::HashSet<_> = ir
                        .statement(v)
                        .unwrap()
                        .operands
                        .iter()
                        .filter_map(|&o| ir.operand(o))
                        .map(|o| std::mem::discriminant(&o.source))
                        .collect();
                    unions += usize::from(kinds.len() > 1);
                    assert!(
                        crate::statement::given::takes(&ir, v, statement),
                        "`{query}`: statement %{v} is not taken"
                    );
                }
            }
        }
    }
    assert!(accepted > 1000, "{accepted} queries accepted");
    assert!(unions >= written.len() - 1, "{unions} unions of two kinds");
}
