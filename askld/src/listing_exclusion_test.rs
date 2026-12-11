//! Exclusions are read inside the optional statement (roadmap unit L2c).
//!
//! The read that lists what a statement relates to (the derive behind
//! `"main" { }`, `"main" { not "a" }`) is a pre-read: it runs under its
//! LIMIT, and the by-id re-read after it applies the statement's whole
//! predicate (`current`).  Two rules make that pre-read right:
//!
//! - **One polarity rule for `not`.**  A channel that has no expression for
//!   a test may drop it only where dropping widens.  Under `not`, a test
//!   with no expression makes the whole enclosing `not` absent in that
//!   channel: `not (func and "a")` must never be read as `not func`, which
//!   leaves out rows the user kept, before the limit, where no re-read can
//!   bring them back.
//! - **Exclusions inside the read.** Every node leaf a statement can write
//!   (bare name, glob, full-name glob, package, project as well as exact name,
//!   compound name and type) has an expression in the derive channels, so a
//!   statement's own negative tests and its hidden set leave rows out inside
//!   the optional statement's read, before its LIMIT: a capped optional
//!   statement spends its cap on rows that survive.

use crate::diagnostic::DiagnosticKind;
use crate::statement::ExecutionResult;
use crate::test_util::{
    get_wiretapped_index, run_query, run_query_sql_traced_with_read_cap, run_query_with_read_cap,
    TEST_INPUT_EXCLUSIONS, TEST_INPUT_MODULES,
};

// On the modules fixture (all functions): `test.main` (942) calls `test.a`
// (91) and `test.b` (92).
//
// On the exclusions fixture (all functions, project `app` unless said):
// `app.main` (10) calls six functions of package `fmt` (`fmt.Sprintf` 20,
// `fmt.Println` 30, `fmt.Errorf` 40, `fmt.Fprintf` 41, `fmt.Sscanf` 42,
// `fmt.Print` 43) and three of its own (`app.run` 50, `app.stop` 60,
// `app.init` 80); `other.Sprintf` (70, project `other`) is called by
// nobody.

fn instances(res: &ExecutionResult) -> Vec<i64> {
    let mut ids: Vec<i64> = res.nodes.as_vec().iter().map(|id| (*id).into()).collect();
    ids.sort();
    ids
}

fn says_incomplete(res: &ExecutionResult) -> bool {
    res.warnings
        .iter()
        .any(|w| w.kind == DiagnosticKind::Truncation)
}

fn messages(res: &ExecutionResult) -> Vec<&str> {
    res.warnings.iter().map(|w| w.message.as_str()).collect()
}

/// Every `(query, answer)` that does not hold, said at once.
fn check_answers(fixture: &str, cases: &[(&str, &[i64])]) {
    let mut wrong = Vec::new();
    for (query, want) in cases {
        let res = run_query(fixture, query);
        let got = instances(&res);
        if got != *want {
            wrong.push(format!(
                "`{query}`: {got:?}, want {want:?} ({:?})",
                messages(&res)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `not (func and "a")` leaves out `test.a` only.  Read as `not func` by a
/// channel that dropped the name, it left out every child before the
/// limit, and the re-read could not bring them back.
#[test]
fn a_not_over_a_test_the_optional_statement_cannot_read_excludes_no_more_than_written() {
    check_answers(
        TEST_INPUT_MODULES,
        &[
            (r#""test.main" { not (func and "a") }"#, &[92, 942]),
            (r#""test.main" { not ("a" and func) }"#, &[92, 942]),
            (
                r#""test.main" { context hide(func and "a"); func }"#,
                &[92, 942],
            ),
        ],
    );
}

/// The same with a package, a glob and a project under the `not`.
#[test]
fn a_not_over_a_package_glob_or_project_excludes_no_more_than_written() {
    check_answers(
        TEST_INPUT_EXCLUSIONS,
        &[
            (
                r#""app.main" { not (func and package("fmt")) }"#,
                &[10, 50, 60, 80],
            ),
            (
                r#""app.main" { context hide(func and package("fmt")); func }"#,
                &[10, 50, 60, 80],
            ),
            (
                r#""app.main" { not (func and g"*rint*") }"#,
                &[10, 40, 42, 50, 60, 80],
            ),
            (
                r#""app.main" { not (project("app") and "Sprintf") }"#,
                &[10, 30, 40, 41, 42, 43, 50, 60, 80],
            ),
        ],
    );
}

/// Under a read cap of 2 the optional statement of `app.main` reads at most
/// three rows, and `app.main` refers to nine functions: the read is cut, and
/// the answer says it is incomplete.
#[test]
fn an_optional_statement_of_nine_under_a_cap_of_two_is_cut() {
    let res = run_query_with_read_cap(TEST_INPUT_EXCLUSIONS, r#""app.main" { }"#, 2);
    assert!(says_incomplete(&res), "{:?}", messages(&res));
    assert_eq!(instances(&res).len(), 1 + 3, "{:?}", instances(&res));
}

/// With a package, a name, a glob or a full-name glob left out, by the
/// statement's own `not` or by its hidden set, the optional statement's read
/// spends its three rows on children that survive: more than the cap of two are
/// left, so the probe is capped and that read decides what is shown.  Read
/// without the exclusion, the read spent its rows on the `fmt` functions, which
/// come first, and the answer showed fewer children than the cap although more
/// survive.  Still cut, and said to be: more than the cap survive.
#[test]
fn a_capped_optional_statement_spends_its_cap_on_rows_that_survive() {
    let mut wrong = Vec::new();
    for (query, want) in [
        (
            r#""app.main" { not package("fmt") }"#,
            Some(&[10, 50, 60, 80][..]),
        ),
        (
            r#""app.main" { context hide(package("fmt")); func }"#,
            Some(&[10, 50, 60, 80]),
        ),
        (r#""app.main" { not g"fmt.*" }"#, Some(&[10, 50, 60, 80])),
        (
            r#""app.main" { context hide(g"fmt.*"); func }"#,
            Some(&[10, 50, 60, 80]),
        ),
        // More survive than the read holds: which three is the read's.
        (r#""app.main" { not "Sprintf" }"#, None),
        (r#""app.main" { not g"*rint*" }"#, None),
    ] {
        let res = run_query_with_read_cap(TEST_INPUT_EXCLUSIONS, query, 2);
        let got = instances(&res);
        let holds = match want {
            Some(want) => got == want,
            None => got.len() == 1 + 3 && !got.contains(&20),
        };
        if !holds || !says_incomplete(&res) {
            wrong.push(format!(
                "`{query}`: {got:?}, want {want:?} or app.main and three survivors, said cut ({:?})",
                messages(&res)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The exclusion is a part of the optional statement's reference read itself
/// (the read whose `referenced` step is bounded), not only of the by-id re-read
/// after it: the package, the project and the hidden set alike.
#[tokio::test]
async fn the_exclusion_is_in_the_optional_statements_reference_read() {
    for (query, said) in [
        (
            r#""app.main" { context hide(package("fmt")); func }"#,
            "NOT (( 'fmt'::ltree @> symbols.symbol_path )",
        ),
        (
            r#""app.main" { not package("fmt") }"#,
            "NOT (( 'fmt'::ltree @> symbols.symbol_path )",
        ),
        (
            r#""app.main" { not project("other") }"#,
            "NOT ((\"index\".\"symbols\".\"project_id\" = $",
        ),
        (
            r#""app.main" { not "Sprintf" }"#,
            "NOT ((\"index\".\"symbols\".\"leaf_name\" = $",
        ),
    ] {
        let index = get_wiretapped_index(
            TEST_INPUT_EXCLUSIONS,
            index::db_diesel::SqlResultCache::new(index::db_diesel::DEFAULT_SQL_CACHE_BYTES),
        )
        .await;
        let (_res, trace) = run_query_sql_traced_with_read_cap(index, query, 2)
            .await
            .unwrap();
        let reads: Vec<String> = trace
            .records()
            .into_iter()
            .map(|r| r.sql)
            .filter(|sql| sql.starts_with("WITH drivers AS") && sql.contains(", referenced AS"))
            .collect();
        assert!(!reads.is_empty(), "`{query}` has a reference read");
        assert!(
            reads.iter().all(|sql| sql.contains(said)),
            "`{query}`: {said:?} not in {reads:#?}"
        );
    }
}
