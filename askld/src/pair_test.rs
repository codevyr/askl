//! `and` / `not` between relationship words in the engine (unit PA1;
//! `DECISIONS.md` "The pair test"): parsed and kept, a row test run as
//! today, and an expression decided on the pair refused when the query
//! runs, at the words that wrote it, until its read exists (units PA2 and
//! TT1).  The reference evaluator's answers are `reference_answer/pair_cases.rs`.

use crate::test_util::{
    run_query, run_query_err, TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ROLE_WORDS,
};

fn refused(fixture: &str, query: &str) -> String {
    match run_query_err(fixture, query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e.to_string(),
    }
}

/// WHAT THE ENGINE CANNOT RUN YET IS REFUSED WHEN THE QUERY RUNS, the
/// expression as written, at the words that wrote it: its own, or the
/// `context` line its block holds.
#[test]
fn a_pair_expression_is_refused_when_the_query_runs() {
    for (query, written) in [
        (r#""x" { calls and writes }"#, "calls and writes"),
        (r#""x" { refs and not calls }"#, "refs and not calls"),
        (r#""x" { not calls }"#, "not calls"),
        (
            r#"file("/fs/read_write.c") { has and not refs func }"#,
            "has and not refs",
        ),
        (
            r#""x" { no refs and not calls "t1" }"#,
            "refs and not calls",
        ),
        (
            r#""x28" { context refs and not calls; func { } }"#,
            "refs and not calls",
        ),
    ] {
        let said = refused(TEST_INPUT_ADVERSARIAL_CASES, query);
        assert!(
            said.contains(&format!(
                "`{written}` is not supported yet: the engine cannot run it"
            )),
            "{query}: {said}"
        );
    }
    // At the `context` line: the error points at its words.
    let said = refused(
        TEST_INPUT_ADVERSARIAL_CASES,
        r#""x28" { context refs and not calls; func { } }"#,
    );
    assert!(said.contains("1:17"), "{said}");
}

/// AN EXPRESSION THAT IS A TEST OF ONE ROW RUNS AS TODAY: `calls and refs`
/// is `calls` (a role is stated on a reference).
#[test]
fn a_row_test_written_with_and_runs_as_its_row_test() {
    let nodes = |q: &str| {
        let mut ids: Vec<i64> = run_query(TEST_INPUT_ROLE_WORDS, q)
            .nodes
            .as_vec()
            .into_iter()
            .map(Into::into)
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(
        nodes(r#""caller" { calls and refs }"#),
        nodes(r#""caller" { calls }"#)
    );
    assert_eq!(
        nodes(r#""caller" { refs and takes }"#),
        nodes(r#""caller" { takes }"#)
    );
}
