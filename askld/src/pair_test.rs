//! `and` / `not` between relationship words in the engine (units PA1, PA2;
//! `DECISIONS.md` "The pair test"): a row test runs as today, a group
//! expression (`calls and writes`, `refs and not calls`) runs as the grouped
//! read, and a two-table expression (`has and not refs`, a bare `not calls`)
//! is refused when the query runs, at the words that wrote it, until unit
//! TT1.  The reference evaluator's answers are `reference_answer/pair_cases.rs`;
//! the agreement test holds the engine to them (`reference_answer::corpus::PAIR`).

use crate::diagnostic::DiagnosticKind;
use crate::test_util::{
    run_query, run_query_err, run_query_with_read_cap, run_query_with_walk_budgets,
    TEST_INPUT_ADVERSARIAL_CASES, TEST_INPUT_ROLE_WORDS,
};

fn refused(fixture: &str, query: &str) -> String {
    match run_query_err(fixture, query) {
        Ok(_) => panic!("`{query}` must be refused"),
        Err(e) => e.to_string(),
    }
}

fn messages(fixture: &str, query: &str) -> Vec<String> {
    run_query(fixture, query)
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .collect()
}

fn symbols(fixture: &str, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = run_query(fixture, query)
        .nodes
        .0
        .iter()
        .map(|n| n.symbol.id.into())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// WHAT THE ENGINE CANNOT RUN YET IS REFUSED WHEN THE QUERY RUNS: a
/// two-table expression (unit TT1), as written, at the words that wrote it.
#[test]
fn a_two_table_expression_is_refused_when_the_query_runs() {
    for (query, written) in [
        (r#""x" { not calls }"#, "not calls"),
        (
            r#"file("/fs/read_write.c") { has and not refs func }"#,
            "has and not refs",
        ),
        (r#""vfs_read" { calls and has }"#, "calls and has"),
    ] {
        let said = refused(TEST_INPUT_ADVERSARIAL_CASES, query);
        assert!(
            said.contains(&format!(
                "`{written}` is not supported yet: the engine cannot run it"
            )),
            "{query}: {said}"
        );
    }
}

/// A GROUP EXPRESSION RUNS (unit PA2): in a core's line, from either side,
/// it is the sibling lines when its child names one symbol (`DECISIONS.md`
/// "The pair test": `refs and not calls "x"` is `{ refs "x" ; no calls "x"
/// }`), and in a listing it shows the pairs known true.  The agreement test
/// holds every such query to the oracle; these are the laws in the engine.
#[test]
fn a_group_expression_runs_as_the_grouped_read() {
    for name in ["counter", "hook", "plain", "my_read", "direct"] {
        let pair = symbols(
            TEST_INPUT_ROLE_WORDS,
            &format!(r#"func {{ refs and not calls "{name}" }}"#),
        );
        let lines = symbols(
            TEST_INPUT_ROLE_WORDS,
            &format!(r#"func {{ refs "{name}" ; no calls "{name}" }}"#),
        );
        assert_eq!(pair, lines, "`{name}`");
    }
    // `caller` writes and takes `counter`, calls `hook` and `shared`.
    assert_eq!(
        symbols(TEST_INPUT_ROLE_WORDS, r#""caller" { refs and not calls }"#),
        vec![1, 11]
    );
    // Fixture R, case 13: t3 alone; t2 states no role.
    assert_eq!(
        symbols(
            TEST_INPUT_ADVERSARIAL_CASES,
            r#""x" { refs and not calls }"#
        ),
        vec![2001, 2013]
    );
}

/// THE UNDECIDED SENTENCE OF A LISTING (the owner's text of 12-24): the
/// expression in place of the word, and the way out with a type word when
/// the statement wrote nothing beside its words and some symbol passed over
/// is of a kind whose references state no role (here `T`, a type, and `M`,
/// a macro).
#[test]
fn a_listing_says_what_its_pairs_left_undecided() {
    assert_eq!(
        messages(TEST_INPUT_ROLE_WORDS, r#""caller" { refs and not calls }"#),
        vec![
            "`refs and not calls` passed over 4 symbols that `\"caller\"` names without stating \
             a role: `M`, `T`, `maybe` and 1 more. Whether they are what `refs and not calls` \
             asks for is not known; `refs` in its place lists them, and a type word (`refs and \
             not calls func`) asks only what states a role"
        ]
    );
    // Every symbol passed over is a function: a type word would leave as
    // many undecided, so the way out is not offered.
    assert_eq!(
        messages(
            TEST_INPUT_ADVERSARIAL_CASES,
            r#""x" { refs and not calls }"#
        ),
        vec![
            "`refs and not calls` passed over 1 symbol that `\"x\"` names without stating a \
             role: `t2`. Whether it is what `refs and not calls` asks for is not known; `refs` \
             in its place lists it"
        ]
    );
    // The statement names a type already: no way out to offer.
    let said = messages(
        TEST_INPUT_ROLE_WORDS,
        r#""caller" { refs and not calls func }"#,
    );
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(!said[0].contains("a type word"), "{said:?}");
    // Every pair decided: nothing said.
    assert_eq!(
        messages(TEST_INPUT_ROLE_WORDS, r#""via" { refs and not takes }"#),
        Vec::<String>::new()
    );
}

/// THE UNDECIDED SENTENCE OF A REQUIRED LINE (parents left out): unit NO3's
/// form for an unstated role, the expression in place of the word.
#[test]
fn a_required_line_says_which_parents_it_could_not_decide() {
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#"func { refs and not calls "plain" }"#
        ),
        vec![
            "1 symbol in `func` is left out: it refers to `\"plain\"` without stating a role, so \
             `refs and not calls` could not be decided for it. `refs \"plain\"` in its place \
             lists it."
        ]
    );
}

/// UNDER `no`, UNKNOWN IS NEVER A YES: the parent is left out, and NO3's
/// sentence names the whole expression.
#[test]
fn under_no_an_undecided_pair_leaves_its_parent_out_and_says_so() {
    let res = run_query(
        TEST_INPUT_ROLE_WORDS,
        r#""caller" { no refs and not calls func }"#,
    );
    assert!(res.nodes.0.is_empty());
    let said: Vec<&str> = res.warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(
        said,
        vec![
            "1 symbol in `\"caller\"` is left out: it refers to `func` without stating a role, \
             so `no refs and not calls` could not be decided for it. `no refs func` asks for no \
             reference at all."
        ]
    );
    // Every pair known: `via` calls each function it names.
    assert_eq!(
        symbols(
            TEST_INPUT_ROLE_WORDS,
            r#""via" { no refs and not calls func }"#
        ),
        vec![3]
    );
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#""via" { no refs and not calls func }"#
        ),
        Vec::<String>::new()
    );
}

/// DECISION 9: an expression that negates nothing and asks a stated role
/// cannot be true in an index that states no roles: the answer is empty,
/// with the sentence in use, the expression in place of the word.  An
/// expression with `not` is not folded: its pairs are undecided.
#[test]
fn an_index_without_roles_is_said_once_for_a_positive_expression() {
    assert_eq!(
        messages(
            TEST_INPUT_ROLE_WORDS,
            r#""old_caller" { calls and writes }"#
        ),
        vec![
            "the `silent` index states no roles; `calls and writes` cannot match there. `refs` \
             in place of `calls and writes` lists its references"
        ]
    );
    let said = messages(
        TEST_INPUT_ROLE_WORDS,
        r#""old_caller" { refs and not calls }"#,
    );
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("`refs and not calls` passed over 2 symbols"),
        "{said:?}"
    );
}

/// AN EMPTY `and` (the owner's text of 12-24): only on an empty answer, and
/// only when the `or` of the same words finds something.
#[test]
fn an_empty_and_offers_the_or_form_when_it_finds_something() {
    assert_eq!(
        messages(TEST_INPUT_ROLE_WORDS, r#""via" { calls and writes }"#),
        vec![
            "nothing `\"via\"` relates to is both `calls` and `writes`, so `calls and writes` \
             keeps none: `calls or writes` lists either"
        ]
    );
    // The `or` form finds nothing either: `via` writes and takes nothing
    // (the answer says it found nothing, unit N5).
    let said = messages(TEST_INPUT_ROLE_WORDS, r#""via" { writes and takes }"#);
    assert!(said.iter().all(|m| !m.contains("lists either")), "{said:?}");
    // Not empty: nothing about `or`.
    let said = messages(TEST_INPUT_ROLE_WORDS, r#""caller" { calls and takes }"#);
    assert!(said.iter().all(|m| !m.contains("lists either")), "{said:?}");
}

/// A WALK CUT AT ITS BUDGET (decisions 11, 12): a pair whose lines were not
/// all read is undecided, never kept, where more lines could make it false
/// (`not`); the answer says it is cut ("none found … within the read's
/// limit").  An expression with no `not` keeps what it found true: a lower
/// bound.  Every row shown is a row of the whole answer.
#[test]
fn a_cut_walk_decides_a_pair_only_where_more_lines_cannot_undo_it() {
    for query in [
        r#""caller" { refs and not calls "counter" or "hook" }"#,
        r#""caller" { calls and takes "counter" or "hook" }"#,
    ] {
        let whole = symbols(TEST_INPUT_ROLE_WORDS, query);
        assert!(!whole.is_empty(), "{query}");
        let (res, ctx) = run_query_with_walk_budgets(TEST_INPUT_ROLE_WORDS, query, (1, 1));
        let mut cut: Vec<i64> = res.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
        cut.sort();
        cut.dedup();
        assert!(
            cut.iter().all(|s| whole.contains(s)),
            "{query}: {cut:?} {whole:?}"
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == DiagnosticKind::Truncation),
            "{query}: {:?}",
            res.warnings
        );
        // The walk stopped at its budget, and the grouped read judged what
        // it read.
        let core = ctx.compiled.cores.first().expect("a compiled core");
        assert!(core.walked.iter().any(|w| w.stopped()), "{query}");
        assert!(!core.pairs.is_empty(), "{query}");
    }
}

/// THE READ CAP COUNTS SYMBOLS (§4g): a listing decided on the pair keeps
/// the rows of at most `cap` symbols and says it is cut past them.
#[test]
fn a_listing_decided_on_the_pair_is_kept_to_the_cap_in_symbols() {
    // `multi` calls six slots, `helper` and `fp`, and takes none of them.
    let whole = symbols(TEST_INPUT_ROLE_WORDS, r#""multi" { calls and not takes }"#);
    assert!(whole.len() > 3, "{whole:?}");
    let res = run_query_with_read_cap(
        TEST_INPUT_ROLE_WORDS,
        r#""multi" { calls and not takes }"#,
        1,
    );
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == DiagnosticKind::Truncation),
        "{:?}",
        res.warnings
    );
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

/// THE PAIR IS READ FROM ITS PARENT WHERE THE PARENT'S ROWS ARE IN HAND
/// (unit PA2): every line of a pair starts inside its parent, so a hot target
/// (`maybe`, named twelve times) costs nothing past the parent's own
/// references.  Under a target walk budget below its references the answer
/// is still exact: the walk from the target is never made.
#[test]
fn a_hot_target_under_a_small_parent_is_decided_from_the_parent() {
    for query in [
        r#""caller" { refs and not calls "maybe" or "counter" }"#,
        r#""noisy" { refs and not calls "maybe" }"#,
    ] {
        let whole = run_query(TEST_INPUT_ROLE_WORDS, query);
        let (cut, _) = run_query_with_walk_budgets(TEST_INPUT_ROLE_WORDS, query, (2, 1000));
        let ids = |r: &crate::statement::ExecutionResult| {
            let mut v: Vec<i64> = r.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
            v.sort();
            v
        };
        assert_eq!(ids(&cut), ids(&whole), "{query}");
        assert!(
            cut.warnings
                .iter()
                .all(|w| w.kind != DiagnosticKind::Truncation),
            "{query}: {:?}",
            cut.warnings
        );
    }
}

/// THE DRIVER RULE (unit PA2): parents found from the child are the
/// candidates a positive word of the expression reaches (`takes`); only
/// their pairs are judged.  `maybe` is named twelve times and taken nowhere:
/// `takes and not calls "maybe"` is decided empty, whole, where reading
/// every line to `maybe` would run past a small budget.  The same in a core
/// (the parent required by two children) under a small target walk budget.
#[test]
fn a_parent_found_from_the_child_is_driven_by_a_positive_word() {
    let res = run_query_with_read_cap(
        TEST_INPUT_ROLE_WORDS,
        r#"func { takes and not calls "maybe" }"#,
        1,
    );
    assert!(
        res.nodes.0.iter().all(|n| i64::from(n.symbol.id) == 10),
        "{:?}",
        res.nodes.0.len()
    );
    assert!(
        res.warnings
            .iter()
            .all(|w| w.kind != DiagnosticKind::Truncation),
        "{:?}",
        res.warnings
    );
    let query = r#"func { takes and not calls "counter" ; refs "maybe" }"#;
    let whole = symbols(TEST_INPUT_ROLE_WORDS, query);
    let (cut, _) = run_query_with_walk_budgets(TEST_INPUT_ROLE_WORDS, query, (2, 1000));
    let mut got: Vec<i64> = cut.nodes.0.iter().map(|n| n.symbol.id.into()).collect();
    got.sort();
    got.dedup();
    assert_eq!(got, whole, "{:?}", cut.warnings);
}
