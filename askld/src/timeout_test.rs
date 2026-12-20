use crate::cfg::ControlFlowGraph;
use crate::execution_context::ExecutionContext;
use crate::parser::parse;
use crate::test_util::{create_index_with_timeout, get_shared_db_url, TEST_INPUT_A};
use tokio::runtime::Runtime;
use tokio::task;

#[test]
fn timeout_error_propagates_with_statement_location() {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        let url = get_shared_db_url(TEST_INPUT_A);
        let index = create_index_with_timeout(url, 1).await;
        let cfg = ControlFlowGraph::from_symbols(index);

        let query = r#"func("main")"#;
        let ast = parse(query).unwrap();
        // Empty root set: resolving roots through a 1ms-timeout index would
        // itself time out, and the timeout fires on the query SQL regardless.
        let mut ctx = ExecutionContext::new(vec![]);
        let result = ast.execute(&mut ctx, &cfg).await;

        let err = match result {
            Err(e) => e,
            Ok(_) => panic!("Expected error from timed-out query"),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("statement timeout"),
            "Error should contain 'statement timeout', got: {}",
            msg,
        );
        // The error should point to the statement's span, not (0,0)
        match err.line_col {
            pest::error::LineColLocation::Span((l, c), _) => {
                assert_eq!(l, 1, "Expected line 1");
                assert_eq!(c, 1, "Expected column 1");
            }
            pest::error::LineColLocation::Pos((l, c)) => {
                assert_eq!(l, 1, "Expected line 1");
                assert_eq!(c, 1, "Expected column 1");
            }
        }
    });
}

#[test]
fn multistatement_timeout_identifies_statement() {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        let url = get_shared_db_url(TEST_INPUT_A);
        let index = create_index_with_timeout(url, 1).await;
        let cfg = ControlFlowGraph::from_symbols(index);

        let query = "func(\"main\")\nfunc(\"other\")";
        let ast = parse(query).unwrap();
        // Empty root set — see timeout_error_propagates_with_statement_location.
        let mut ctx = ExecutionContext::new(vec![]);
        let result = ast.execute(&mut ctx, &cfg).await;

        let err = match result {
            Err(e) => e,
            Ok(_) => panic!("Expected error from timed-out query"),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("statement timeout"),
            "Error should contain 'statement timeout', got: {}",
            msg,
        );
        // Should point to the first statement (line 1)
        match err.line_col {
            pest::error::LineColLocation::Span((l, _), _) => {
                assert_eq!(l, 1, "Expected timeout error on line 1 (first statement)");
            }
            pest::error::LineColLocation::Pos((l, _)) => {
                assert_eq!(l, 1, "Expected timeout error on line 1 (first statement)");
            }
        }
    });
}

// ---- Unit N8: the whole execution's time limit names the statement in
// progress, not the whole query. ----

/// Where an error stands: its start and end (line, column).
fn stands_at(err: &pest::error::Error<crate::parser::Rule>) -> ((usize, usize), (usize, usize)) {
    match err.line_col {
        pest::error::LineColLocation::Span(start, end) => (start, end),
        pest::error::LineColLocation::Pos(at) => (at, at),
    }
}

/// The top-level statement of `query` whose words are `words`.
fn top_level(
    root: &std::rc::Rc<crate::statement::Statement>,
    words: &str,
) -> std::rc::Rc<crate::statement::Statement> {
    root.scope()
        .statements()
        .find(|s| s.command().place().as_str().trim() == words)
        .unwrap_or_else(|| panic!("a top-level statement `{words}`"))
}

/// Once every tree is answered the execution works on the whole query (its
/// notices, lines and answer), so an executed query names no statement: a
/// time limit that ran out there would stand at the whole query.  That a
/// tree names its statement while it is answered is
/// [`a_time_limit_that_runs_out_names_the_statement_it_stopped_in`].
#[test]
fn an_executed_query_names_no_statement_in_progress() {
    let query = "\"main\"\n  \"a\" { \"b\" }";
    let (_, ctx) = crate::test_util::run_query_with_context(TEST_INPUT_A, query, None);
    assert!(ctx.statement_in_progress().is_none());
}

/// The error of the whole execution's time limit stands at the statement in
/// progress, and at the whole query only when none was started.
#[test]
fn the_time_limits_error_stands_at_the_statement_in_progress() {
    let query = "\"main\"\n  \"a\" { \"b\" }";
    let limit = std::time::Duration::from_millis(5);
    let mut ctx = ExecutionContext::new(vec![]);
    let err = ctx.timeout_error(query, limit);
    assert_eq!(
        stands_at(&err),
        ((1, 1), (2, 14)),
        "nothing started: the whole query"
    );
    assert!(err.to_string().contains("time limit"), "{err}");

    let root = parse(query).unwrap();
    ctx.working_on(&top_level(&root, r#""a""#));
    let err = ctx.timeout_error(query, limit);
    assert_eq!(stands_at(&err), ((2, 3), (2, 6)), "at `\"a\"`: {err}");
}

/// A real time limit, through the combinator the server wraps the execution
/// in, run out at once: the inner future runs to its first wait on the
/// database, then the limit fires.  The error names the statement it stopped
/// in.
#[test]
fn a_time_limit_that_runs_out_names_the_statement_it_stopped_in() {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        let url = get_shared_db_url(TEST_INPUT_A);
        // A pool of its own, so no read is answered from a cache shared
        // with other tests; PostgreSQL's own limit far off.
        let index = create_index_with_timeout(url, 60_000).await;
        let roots = index.load_root_layers().await.unwrap();
        let cfg = ControlFlowGraph::from_symbols(index);
        let query = "\n  \"main\" { \"b\" }";
        let ast = parse(query).unwrap();
        let mut ctx = ExecutionContext::new(roots);
        let limit = std::time::Duration::ZERO;
        let outcome = tokio::time::timeout(limit, ast.execute(&mut ctx, &cfg)).await;
        assert!(outcome.is_err(), "the limit ran out");
        let err = ctx.timeout_error(query, limit);
        assert_eq!(stands_at(&err), ((2, 3), (2, 9)), "at `\"main\"`: {err}");
    });
}

// ---- Unit N10: an error of a statement's own work (its read, its
// materialisation, its probe) stands at the statement's words, where every
// message about a statement stands (`Command::place`), not at its whole text
// with its braces. ----

/// Run `query` on fixture A over connections whose PostgreSQL statement
/// timeout is 1 ms, so the first read that reaches the database fails.  The
/// reads of `warm`, run first on an ordinary pool sharing the same SQL result
/// cache, are answered from that cache and do not fail.  The error.
fn first_failed_read(warm: &str, query: &str) -> pest::error::Error<crate::parser::Rule> {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        let url = get_shared_db_url(TEST_INPUT_A);
        let roots = crate::test_util::get_shared_index(TEST_INPUT_A)
            .await
            .load_root_layers()
            .await
            .unwrap();
        let cache =
            index::db_diesel::SqlResultCache::new(index::db_diesel::DEFAULT_SQL_CACHE_BYTES);
        if !warm.is_empty() {
            let index = index::db_diesel::Index::connect(url)
                .await
                .unwrap()
                .with_sql_cache(cache.clone());
            let cfg = ControlFlowGraph::from_symbols(index);
            let mut ctx = ExecutionContext::new(roots.clone());
            let warmed = parse(warm).unwrap().execute(&mut ctx, &cfg).await;
            assert!(warmed.is_ok(), "`{warm}` runs");
        }
        let index = create_index_with_timeout(url, 1)
            .await
            .with_sql_cache(cache);
        let cfg = ControlFlowGraph::from_symbols(index);
        let mut ctx = ExecutionContext::new(roots);
        match parse(query).unwrap().execute(&mut ctx, &cfg).await {
            Err(err) => err,
            Ok(_) => panic!("`{query}` fails on its first read"),
        }
    })
}

/// Where `words`, written once on the one line of `query`, stand.  A
/// statement's words run from its first written character to its last,
/// before its braces and without the space before them.
fn the_words(query: &str, words: &str) -> ((usize, usize), (usize, usize)) {
    assert_eq!(
        query.matches(words).count(),
        1,
        "`{words}` once in `{query}`"
    );
    let start = query.find(words).unwrap();
    ((1, start + 1), (1, start + words.len() + 1))
}

/// A probe that fails stands at the words of its statement: a top-level
/// statement, not its braces.
#[test]
fn a_failed_probe_stands_at_the_words_of_a_top_level_statement() {
    let query = r#""main" { "b" }"#;
    let err = first_failed_read("", query);
    assert!(
        err.to_string().contains("cardinality probe failed"),
        "{err}"
    );
    assert_eq!(stands_at(&err), the_words(query, r#""main""#), "{err}");
}

/// The same for a nested statement: the words of `"b"`, not `"b" { "c" }`
/// (the probe of `"main"` is answered from the cache).
#[test]
fn a_failed_probe_stands_at_the_words_of_a_nested_statement() {
    let query = r#""main" { "b" { "c" } }"#;
    let err = first_failed_read(r#""main""#, query);
    assert!(
        err.to_string().contains("cardinality probe failed"),
        "{err}"
    );
    assert_eq!(stands_at(&err), the_words(query, r#""b""#), "{err}");
}

/// A materialisation that fails stands at the words of its statement, at
/// the top level and nested.
#[test]
fn a_failed_materialisation_stands_at_the_words_of_its_statement() {
    for (query, words) in [
        (r#"search("n10_top") { }"#, r#"search("n10_top")"#),
        (r#"{ search("n10_nested") { } }"#, r#"search("n10_nested")"#),
    ] {
        let err = first_failed_read("", query);
        assert_eq!(stands_at(&err), the_words(query, words), "{err}");
    }
}

/// A statement that wrote no words stands at its whole text: the read of
/// `{ }` from its neighbour (the reads of `"main"` are answered from the
/// cache).
#[test]
fn a_failed_read_of_a_statement_without_words_stands_at_its_text() {
    let query = r#""main" { { } }"#;
    let err = first_failed_read(r#""main""#, query);
    assert!(err.to_string().contains("Failed to read"), "{err}");
    assert_eq!(stands_at(&err), ((1, 10), (1, 13)), "{err}");
}

// ---- Unit N11: a time limit that runs out inside a tree stands at the
// statement whose read is running, not at the tree's top-level statement. ----

use index::db_diesel::sql_trace::{Issuer, Step};

/// Run `query` on `fixture` over connections whose PostgreSQL statement
/// timeout is far off, sharing an SQL result cache with an ordinary pool
/// that ran `warm` first (its reads are then answered from the cache and do
/// not wait), with K and D `tests_and_depth` if given, until `stop` holds
/// of the reads in flight (asked each time the execution waits) or, with no
/// `stop`, until the server's time limit of zero runs out.  The error of the
/// time limit, made while the execution is alive.
fn stopped(
    fixture: &str,
    warm: &str,
    query: &str,
    tests_and_depth: Option<(usize, usize)>,
    stop: Option<fn(&[Issuer]) -> bool>,
) -> pest::error::Error<crate::parser::Rule> {
    let mut rt = Runtime::new().unwrap();
    let local = task::LocalSet::new();
    local.block_on(&mut rt, async {
        let url = get_shared_db_url(fixture);
        let roots = crate::test_util::get_shared_index(fixture)
            .await
            .load_root_layers()
            .await
            .unwrap();
        let cache =
            index::db_diesel::SqlResultCache::new(index::db_diesel::DEFAULT_SQL_CACHE_BYTES);
        if !warm.is_empty() {
            let index = index::db_diesel::Index::connect(url)
                .await
                .unwrap()
                .with_sql_cache(cache.clone());
            let cfg = ControlFlowGraph::from_symbols(index);
            let mut ctx = ExecutionContext::new(roots.clone());
            let warmed = parse(warm).unwrap().execute(&mut ctx, &cfg).await;
            assert!(warmed.is_ok(), "`{warm}` runs");
        }
        let index = create_index_with_timeout(url, 60_000)
            .await
            .with_sql_cache(cache);
        let cfg = ControlFlowGraph::from_symbols(index);
        let mut ctx = ExecutionContext::new(roots);
        if let Some((tests, depth)) = tests_and_depth {
            ctx.budgets.tests = tests;
            ctx.budgets.depth = depth;
        }
        let progress = ctx.progress();
        let ast = parse(query).unwrap();
        let limit = std::time::Duration::ZERO;
        let outcome = match stop {
            None => {
                progress
                    .within(limit, query, ast.execute(&mut ctx, &cfg))
                    .await
            }
            Some(stop) => {
                let stopped = std::future::poll_fn(|_| {
                    if stop(&progress.reads().issuers()) {
                        std::task::Poll::Ready(progress.timeout_error(query, limit))
                    } else {
                        std::task::Poll::Pending
                    }
                });
                crate::execution_context::first_of(ast.execute(&mut ctx, &cfg), stopped).await
            }
        };
        match outcome {
            Err(err) => {
                assert!(err.to_string().contains("time limit"), "{err}");
                err
            }
            Ok(_) => panic!("`{query}` is stopped"),
        }
    })
}

/// THREE LEVELS DEEP: the probes of `"main"` and `"b"` are answered from the
/// cache, those of `"c"` and `"d"` wait on the database when the limit runs
/// out, and the one that started first, `"c"`'s, is named.
const DEEP: &str = r#""main" { "b" { "c" { "d" } } }"#;
const DEEP_WARM: &str = "\"main\"\n\"b\"";

#[test]
fn a_time_limit_names_the_nested_statement_whose_read_is_running() {
    let err = stopped(TEST_INPUT_A, DEEP_WARM, DEEP, None, None);
    assert_eq!(stands_at(&err), the_words(DEEP, r#""c""#), "{err}");
}

/// THE TWO TIMEOUT PATHS AGREE: PostgreSQL's statement timeout in the same
/// situation fails the same read first, and its error stands at the same
/// words.
#[test]
fn the_statement_timeout_stands_where_the_time_limit_does() {
    let limit = stopped(TEST_INPUT_A, DEEP_WARM, DEEP, None, None);
    let statement_timeout = first_failed_read(DEEP_WARM, DEEP);
    assert_eq!(
        stands_at(&statement_timeout),
        stands_at(&limit),
        "{statement_timeout}\n{limit}"
    );
}

/// A top-level statement whose own work is running is named, as in N8.
#[test]
fn a_time_limit_names_a_top_level_statement_whose_read_is_running() {
    let query = r#""main" { "b" }"#;
    let err = stopped(TEST_INPUT_A, "", query, None, None);
    assert_eq!(stands_at(&err), the_words(query, r#""main""#), "{err}");
}

fn a_core_read_in_flight(reads: &[Issuer]) -> bool {
    reads.iter().any(|r| matches!(r.step, Step::Compiled(_)))
}

fn a_stage_in_flight(reads: &[Issuer]) -> bool {
    reads.iter().any(|r| matches!(r.step, Step::Stage(_)))
}

/// A COMPILED CORE'S READ, which reads every statement of the core in one
/// SQL statement, is issued for the core's root, and a limit that runs out
/// while it runs stands there, where its error stands: `"e"`, the smaller,
/// roots this core (`explain_test::a_core_with_all_is_read_as_any_core`),
/// not the top-level statement.
#[test]
fn a_time_limit_in_a_core_read_names_the_cores_root() {
    let query = r#"all where func { "e" }"#;
    let err = stopped(TEST_INPUT_A, "", query, None, Some(a_core_read_in_flight));
    assert_eq!(stands_at(&err), the_words(query, r#""e""#), "{err}");
}

/// A core read in stages (K = D = 1): each stage is issued for the statement
/// it reads, and stands there.  The stages of a round run at once; the one
/// named is the first started of those running, here the first `some func`,
/// not the top-level `"top"`.
#[test]
fn a_time_limit_in_a_stage_names_the_statement_the_stage_reads() {
    let query = r#""top" { some func { some func { some func { some func { "bottom" } } } } }"#;
    let err = stopped(
        crate::test_util::TEST_INPUT_SLOT_CHAIN,
        "",
        query,
        Some((1, 1)),
        Some(a_stage_in_flight),
    );
    assert_eq!(stands_at(&err), ((1, 9), (1, 18)), "{err}");
}
