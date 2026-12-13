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
    assert_eq!(stands_at(&err), ((2, 3), (2, 7)), "at `\"a\"`: {err}");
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
        assert_eq!(stands_at(&err), ((2, 3), (2, 10)), "at `\"main\"`: {err}");
    });
}
